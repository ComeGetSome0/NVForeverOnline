//! Voice chat on an online server (docs/design/online-server.md §26.145): the players talk
//! to each other by voice, heard from where each speaker stands. NVForever's own feature
//! (the original game has none), so nothing here is a parity target [design].
//!
//! - **Capture** ([`Capture`], a thread of its own): the microphone (the settings page's
//!   Microphone row, else the system's default input) through cpal, the same cpal the
//!   sound output uses (`rodio::cpal`). Its samples are made mono and 48 kHz, cleaned of
//!   noise by RNNoise (`nnnoiseless`, the Noise Suppression row) in 10 ms blocks, brought
//!   down to 16 kHz and encoded by Opus (`opus-rs`, pure Rust) in 20 ms frames
//!   ([`FRAME`]) at [`BITRATE`]: about 2.5 KB a second while talking, nothing in silence.
//! - **When it sends** (the Voice Chat row, [`Mode`]): Push to Talk sends while the Push to
//!   Talk control is held (`Control::VoiceTalk`, U or the mouse's fifth button); Open Mic
//!   sends while RNNoise hears a voice (or, with noise suppression off, while the sound is
//!   louder than the Sensitivity row says), and [`OPEN_HANG`] after, so a word's end is not
//!   cut. Off sends nothing and closes the microphone. Nothing is sent but on a server
//!   whose voice is on ([`VoiceChat::server`], set by the game's online side).
//! - **Each frame** carries how loud it is ([`level_of`], 0 to 255), so a listener moves
//!   the speaker's mouth without decoding it twice.
//! - **Playback** ([`Speaker`]): each speaker heard is a sound of its own in the Voice
//!   category's mixer (`audio_out`, so the Voice volume and the master volume count), at
//!   16 kHz stereo. Its packets wait in a jitter buffer ([`Jitter`]): playing starts once
//!   [`JITTER_START`] frames (60 ms) are in; a frame lost on the way is filled in by Opus'
//!   own concealment, up to [`CONCEAL_MAX`] in a row; a buffer that ran dry waits for
//!   [`JITTER_START`] again; one more than [`JITTER_MAX`] ahead skips to catch up.
//! - **Heard where it is said**: the game's online side names where each speaker's mouth
//!   is ([`VoiceChat::mouths`], game space; absent: not in this player's place). The voice
//!   is panned as the world's sounds are (`sfx::pan_gains`) and fades with distance to
//!   nothing at the server's voice range ([`distance_gain`]), times the Voice Chat Volume
//!   row. A speaker not heard for [`SPEAKER_GONE`] seconds is let go.
//! - **The mouth**: [`VoiceChat::mouth`] is how loud the frame playing now is, eased
//!   ([`MOUTH_EASE`]), for the speaker's face (`nvforever::online::voice`).
//!
//! Log: `voice chat: ...`: the microphone opened (its rate and channels) or failing, a
//! speaker heard and let go, and once a minute while talking or hearing a line of counts.

use bevy::prelude::*;
use rodio::cpal;
use rodio::cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::{BTreeMap, HashMap};
use std::num::NonZero;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::audio_out::{AudioOut, SoundCategory};
use crate::bindings::{Control, ControlInput};
use crate::settings::{add_choice_list, add_setting, choice_index, choice_of, ChoiceList, Setting, Slider};
use crate::PlayState;

/// The codec's rate (Hz): wideband speech, Opus' SILK mode [design].
pub const RATE: u32 = 16_000;
/// Samples in one frame: 20 ms at [`RATE`].
pub const FRAME: usize = 320;
/// The encoder's bitrate (bits a second) [design: clear wideband speech].
pub const BITRATE: i32 = 20_000;
/// The rate noise suppression runs at (RNNoise's own) and its block (10 ms).
const DENOISE_RATE: u32 = 48_000;
const DENOISE_BLOCK: usize = nnnoiseless::DenoiseState::FRAME_SIZE;
/// Frames in before a speaker starts playing (60 ms) [design].
pub const JITTER_START: usize = 3;
/// Frames ahead past which a speaker skips on to catch up (240 ms) [design].
pub const JITTER_MAX: usize = 12;
/// Lost frames in a row filled in by the codec before the voice falls silent [design].
pub const CONCEAL_MAX: u32 = 5;
/// Seconds a speaker heard of no more is kept before its sound is let go [design].
pub const SPEAKER_GONE: f32 = 10.0;
/// Seconds Open Mic keeps sending after the voice stopped [design].
pub const OPEN_HANG: f32 = 0.3;
/// Seconds a mouth takes to follow the voice's loudness [design].
pub const MOUTH_EASE: f32 = 0.06;
/// Within this many units a voice is heard at full loudness [design: about 2 m].
pub const NEAR: f32 = 150.0;
/// A server's voice range when it has not said one (game units, about 35 m) [design].
pub const RANGE_DEFAULT: f32 = 2500.0;
/// RNNoise's voice probability above which Open Mic sends [design].
const VOICE_PROBABILITY: f32 = 0.6;

/// When this player's voice is sent (the Voice Chat row).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    Off,
    #[default]
    PushToTalk,
    Open,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Off, Mode::PushToTalk, Mode::Open];

    pub fn name(self) -> &'static str {
        match self {
            Mode::Off => "Off",
            Mode::PushToTalk => "Push to talk",
            Mode::Open => "Open mic",
        }
    }
}

/// The settings page's rows (module notes).
#[derive(Resource, Clone, Debug)]
pub struct VoiceChatSettings {
    pub mode: Mode,
    /// The microphone's name; empty: the system's default input.
    pub mic: String,
    pub denoise: bool,
    /// How loud the others' voices are (0 to 1, times the Voice volume).
    pub volume: f32,
    /// Open Mic's sensitivity without noise suppression: 1 sends at the faintest sound, 0
    /// only at a shout.
    pub sensitivity: f32,
    /// The input devices found at the start (by a thread of its own, so a slow audio
    /// system does not hold the start), for the Microphone row.
    pub devices: Arc<Mutex<Vec<String>>>,
}

impl Default for VoiceChatSettings {
    fn default() -> Self {
        VoiceChatSettings { mode: Mode::default(), mic: String::new(), denoise: true, volume: 1.0, sensitivity: 0.5, devices: Arc::default() }
    }
}

/// The Microphone row's name for the system's default input.
pub const DEFAULT_MIC: &str = "Default";

/// Voice chat's state (module notes): what the game's online side sets and takes each
/// frame, the microphone and the speakers heard.
#[derive(Resource, Default)]
pub struct VoiceChat {
    /// The server's voice range (game units) while this game plays on a server whose
    /// voice is on; `None`: nothing is sent or played.
    pub server: Option<f32>,
    /// Frames heard since the last frame (public id, number, level, Opus bytes), put here
    /// by the online side.
    pub heard: Vec<(u32, u16, u8, Vec<u8>)>,
    /// Where each speaker's mouth is now (game space), by public id; a speaker not named
    /// here is not in this player's place and is not heard.
    pub mouths: HashMap<u32, [f32; 3]>,
    /// This player's frames to send (level, Opus bytes), taken by the online side.
    pub out: Vec<(u8, Vec<u8>)>,
    /// This player is sending now.
    pub transmitting: bool,
    speakers: HashMap<u32, Speaker>,
    capture: Option<Capture>,
    /// When the microphone last failed to open (seconds of `Time<Real>`): tried again after
    /// [`RETRY_SECS`].
    failed_at: Option<f64>,
    counts: Counts,
}

/// Seconds between tries to open a microphone that failed.
const RETRY_SECS: f64 = 5.0;

#[derive(Default)]
struct Counts {
    sent: u64,
    heard: u64,
    since: f64,
}

impl VoiceChat {
    /// How open speaker `id`'s mouth is now (0 to 1; 0 when not heard).
    pub fn mouth(&self, id: u32) -> f32 {
        self.speakers.get(&id).map_or(0.0, |s| s.mouth)
    }

    /// The speakers whose voice is heard now (public ids).
    pub fn talking(&self) -> impl Iterator<Item = u32> + '_ {
        self.speakers.iter().filter(|(_, s)| s.mouth > 0.02).map(|(id, _)| *id)
    }
}

// ---- the microphone ---------------------------------------------------------------------

/// What the game and the capture thread share.
#[derive(Default)]
struct CaptureShared {
    /// Push to Talk held (Push to Talk), or the game allows sending (Open Mic).
    gate: AtomicBool,
    open: AtomicBool,
    denoise: AtomicBool,
    /// Open Mic's sensitivity (f32 bits).
    sensitivity: AtomicU32,
    /// The thread is to end.
    stop: AtomicBool,
    /// The thread is sending now.
    sending: AtomicBool,
}

/// The microphone's thread (module notes).
struct Capture {
    shared: Arc<CaptureShared>,
    /// (A `Mutex` only to make the resource `Sync`; the game alone takes from them.)
    packets: Mutex<Receiver<(u8, Vec<u8>)>>,
    /// The thread's word that the device failed (its reason).
    failed: Mutex<Receiver<String>>,
    mic: String,
}

impl Capture {
    fn start(mic: &str) -> Capture {
        let shared = Arc::new(CaptureShared::default());
        let (tx, packets) = mpsc::channel();
        let (fail_tx, failed) = mpsc::channel();
        let s = shared.clone();
        let name = mic.to_string();
        let spawned = std::thread::Builder::new().name("voice-capture".into()).spawn(move || {
            if let Err(e) = capture_thread(&name, &s, &tx) {
                let _ = fail_tx.send(e);
            }
        });
        if let Err(e) = spawned {
            let (fail_tx, failed2) = mpsc::channel();
            let _ = fail_tx.send(format!("no thread: {e}"));
            return Capture { shared, packets: Mutex::new(packets), failed: Mutex::new(failed2), mic: mic.to_string() };
        }
        Capture { shared, packets: Mutex::new(packets), failed: Mutex::new(failed), mic: mic.to_string() }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

/// The input devices' names (the Microphone row).
fn input_devices() -> Vec<String> {
    let host = cpal::default_host();
    let Ok(devices) = host.input_devices() else { return Vec::new() };
    let mut names: Vec<String> = devices.filter_map(|d| d.description().ok().map(|x| x.name().to_string())).collect();
    names.dedup();
    names
}

/// Opens microphone `mic` (empty: the default) and runs until told to stop: samples in,
/// packets out (module notes).
fn capture_thread(mic: &str, shared: &CaptureShared, out: &Sender<(u8, Vec<u8>)>) -> Result<(), String> {
    let host = cpal::default_host();
    let device = if mic.is_empty() {
        host.default_input_device()
    } else {
        host.input_devices().ok().and_then(|mut d| d.find(|d| d.description().is_ok_and(|x| x.name() == mic))).or_else(|| host.default_input_device())
    }
    .ok_or("no microphone")?;
    let name = device.description().map(|d| d.name().to_string()).unwrap_or_else(|_| "an unnamed microphone".into());
    let supported = device.default_input_config().map_err(|e| format!("{name}: {e}"))?;
    let config = supported.config();
    let (rate, channels) = (config.sample_rate, usize::from(config.channels.max(1)));
    let (tx, rx) = mpsc::sync_channel::<Vec<f32>>(64);
    let errored = Arc::new(AtomicBool::new(false));
    let err_flag = errored.clone();
    let on_error = move |e: cpal::StreamError| {
        warn!("voice chat: the microphone: {e}");
        err_flag.store(true, Ordering::Relaxed);
    };
    let stream = match supported.sample_format() {
        cpal::SampleFormat::F32 => build::<f32>(&device, &config, channels, tx, on_error),
        cpal::SampleFormat::I16 => build::<i16>(&device, &config, channels, tx, on_error),
        cpal::SampleFormat::U16 => build::<u16>(&device, &config, channels, tx, on_error),
        cpal::SampleFormat::I32 => build::<i32>(&device, &config, channels, tx, on_error),
        cpal::SampleFormat::I8 => build::<i8>(&device, &config, channels, tx, on_error),
        cpal::SampleFormat::U8 => build::<u8>(&device, &config, channels, tx, on_error),
        f => return Err(format!("{name}: sample format {f:?} is not read")),
    }
    .map_err(|e| format!("{name}: {e}"))?;
    stream.play().map_err(|e| format!("{name}: {e}"))?;
    info!("voice chat: the microphone {name} is open ({rate} Hz, {channels} channels)");
    let mut chain = Chain::new(rate)?;
    while !shared.stop.load(Ordering::Relaxed) {
        if errored.load(Ordering::Relaxed) {
            return Err(format!("{name} stopped"));
        }
        let Ok(block) = rx.recv_timeout(Duration::from_millis(100)) else { continue };
        chain.denoise = shared.denoise.load(Ordering::Relaxed);
        chain.open = shared.open.load(Ordering::Relaxed);
        chain.sensitivity = f32::from_bits(shared.sensitivity.load(Ordering::Relaxed));
        let gate = shared.gate.load(Ordering::Relaxed);
        for p in chain.push(&block, gate) {
            if out.send(p).is_err() {
                return Ok(());
            }
        }
        shared.sending.store(chain.sending, Ordering::Relaxed);
    }
    drop(stream);
    Ok(())
}

/// An input stream of sample type `T`, made mono and handed on in blocks.
fn build<T>(device: &cpal::Device, config: &cpal::StreamConfig, channels: usize, tx: SyncSender<Vec<f32>>, on_error: impl FnMut(cpal::StreamError) + Send + 'static) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    T: cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    device.build_input_stream(
        config,
        move |data: &[T], _: &cpal::InputCallbackInfo| {
            let mono: Vec<f32> = data.chunks(channels).map(|c| c.iter().map(|s| <f32 as cpal::FromSample<T>>::from_sample_(*s)).sum::<f32>() / channels as f32).collect();
            // A full channel drops the block: the thread is behind (it never is for long).
            let _ = tx.try_send(mono);
        },
        on_error,
        None,
    )
}

/// The capture's chain (module notes): resampled to 48 kHz, denoised, brought down to
/// 16 kHz, gated and encoded.
struct Chain {
    /// The device's rate to 48 kHz.
    up: Resampler,
    at48: Vec<f32>,
    denoiser: Box<nnnoiseless::DenoiseState<'static>>,
    clean: Vec<f32>,
    /// The 16 kHz samples waiting for a frame, and the voice probability of the blocks in it.
    at16: Vec<f32>,
    voice: f32,
    encoder: opus_rs::OpusEncoder,
    denoise: bool,
    open: bool,
    sensitivity: f32,
    /// Open Mic: seconds of voice heard left to send after it stopped.
    hang: f32,
    sending: bool,
}

impl Chain {
    fn new(rate: u32) -> Result<Chain, String> {
        let mut encoder = opus_rs::OpusEncoder::new(RATE as i32, 1, opus_rs::Application::Voip).map_err(|e| format!("the voice encoder: {e}"))?;
        encoder.bitrate_bps = BITRATE;
        encoder.use_inband_fec = false;
        Ok(Chain {
            up: Resampler::new(rate, DENOISE_RATE),
            at48: Vec::new(),
            denoiser: nnnoiseless::DenoiseState::new(),
            clean: Vec::new(),
            at16: Vec::new(),
            voice: 0.0,
            encoder,
            denoise: true,
            open: false,
            sensitivity: 0.5,
            hang: 0.0,
            sending: false,
        })
    }

    /// The device's samples in; the frames to send out.
    fn push(&mut self, block: &[f32], gate: bool) -> Vec<(u8, Vec<u8>)> {
        self.up.run(block, &mut self.at48);
        let mut out = Vec::new();
        let mut buf = [0.0f32; DENOISE_BLOCK];
        while self.at48.len() >= DENOISE_BLOCK {
            let input: Vec<f32> = self.at48.drain(..DENOISE_BLOCK).map(|s| s * 32768.0).collect();
            let p = self.denoiser.process_frame(&mut buf, &input);
            self.voice = self.voice.max(p);
            if self.denoise {
                self.clean.extend(buf.iter().map(|s| s / 32768.0));
            } else {
                self.clean.extend(input.iter().map(|s| s / 32768.0));
            }
            // 48 kHz to 16 kHz: a short low-pass (a 5-tap triangle), every third sample.
            while self.clean.len() >= 5 {
                let c = &self.clean;
                self.at16.push((c[0] + 2.0 * c[1] + 3.0 * c[2] + 2.0 * c[3] + c[4]) / 9.0);
                self.clean.drain(..3);
            }
            while self.at16.len() >= FRAME {
                let frame: Vec<f32> = self.at16.drain(..FRAME).collect();
                let voiced = self.voiced(&frame);
                self.voice = 0.0;
                let send = gate && (!self.open || voiced);
                self.sending = send;
                if !send {
                    continue;
                }
                let mut bytes = vec![0u8; VOICE_MAX];
                match self.encoder.encode(&frame, FRAME, &mut bytes) {
                    Ok(n) if n > 0 => {
                        bytes.truncate(n);
                        out.push((level_of(&frame), bytes));
                    }
                    Ok(_) => {}
                    Err(e) => warn_once!("voice chat: a frame was not encoded: {e}"),
                }
            }
        }
        out
    }

    /// Open Mic: whether this frame is sent (a voice heard now, or lately).
    fn voiced(&mut self, frame: &[f32]) -> bool {
        let heard = if self.denoise { self.voice >= VOICE_PROBABILITY } else { f32::from(level_of(frame)) / 255.0 >= 1.0 - self.sensitivity.clamp(0.0, 1.0) * 0.8 };
        if heard {
            self.hang = OPEN_HANG;
        } else {
            self.hang -= FRAME as f32 / RATE as f32;
        }
        heard || self.hang > 0.0
    }
}

/// The most one packet may carry: the link's `nvf_net::net::VOICE_MAX` (this crate does not
/// build the link; the online side drops a longer one).
pub const VOICE_MAX: usize = 400;

/// How loud a frame is, 0 to 255: its RMS from -60 dB (0) to 0 dB (255).
pub fn level_of(frame: &[f32]) -> u8 {
    if frame.is_empty() {
        return 0;
    }
    let rms = (frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32).sqrt();
    if rms <= 1e-6 {
        return 0;
    }
    let db = 20.0 * rms.log10();
    (((db + 60.0) / 60.0).clamp(0.0, 1.0) * 255.0).round() as u8
}

/// A linear resampler from one rate to another, kept across blocks.
struct Resampler {
    step: f64,
    pos: f64,
    last: f32,
}

impl Resampler {
    fn new(from: u32, to: u32) -> Resampler {
        Resampler { step: f64::from(from) / f64::from(to.max(1)), pos: 1.0, last: 0.0 }
    }

    /// `input` resampled onto the end of `out`. Positions count over the last sample of
    /// the block before (index 0) and this block's (1 on).
    fn run(&mut self, input: &[f32], out: &mut Vec<f32>) {
        let Some(&end) = input.last() else { return };
        if (self.step - 1.0).abs() < 1e-9 {
            out.extend_from_slice(input);
            return;
        }
        let n = input.len();
        let at = |i: usize| if i == 0 { self.last } else { input[i - 1] };
        while self.pos < n as f64 {
            let i = self.pos.floor() as usize;
            let f = (self.pos - i as f64) as f32;
            out.push(at(i) * (1.0 - f) + at(i + 1) * f);
            self.pos += self.step;
        }
        self.pos -= n as f64;
        self.last = end;
    }
}

// ---- the speakers -----------------------------------------------------------------------

/// A speaker's packets waiting to be played (module notes), numbered in order.
#[derive(Default)]
pub struct Jitter {
    /// Frames by their number counted on past wrapping ([`Jitter::unwrap`]).
    frames: BTreeMap<i64, (u8, Vec<u8>)>,
    last_seq: Option<(u16, i64)>,
    next: Option<i64>,
    lost_run: u32,
}

/// What a speaker plays next.
#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    /// A frame (its level and bytes).
    Frame(u8, Vec<u8>),
    /// A frame lost: the codec fills it in.
    Lost,
    /// Nothing: silence.
    Silent,
}

impl Jitter {
    /// `seq` counted on from the last number heard (wrapping both ways).
    fn unwrap(&mut self, seq: u16) -> i64 {
        let n = match self.last_seq {
            Some((last, at)) => at + i64::from(seq.wrapping_sub(last) as i16),
            None => i64::from(seq),
        };
        if self.last_seq.is_none_or(|(_, at)| n > at) {
            self.last_seq = Some((seq, n));
        }
        n
    }

    /// A frame heard.
    pub fn push(&mut self, seq: u16, level: u8, frame: Vec<u8>) {
        let n = self.unwrap(seq);
        if self.next.is_some_and(|next| n < next) {
            return;
        }
        self.frames.insert(n, (level, frame));
        // Too far ahead: skip on to the oldest frames kept.
        while self.frames.len() > JITTER_MAX {
            self.frames.pop_first();
        }
        if let (Some(next), Some((&first, _))) = (self.next, self.frames.first_key_value()) {
            if first - next > JITTER_MAX as i64 {
                self.next = Some(first);
            }
        }
    }

    /// The next frame to play (module notes).
    pub fn pull(&mut self) -> Next {
        let Some(next) = self.next else {
            if self.frames.len() < JITTER_START {
                return Next::Silent;
            }
            let (&first, _) = self.frames.first_key_value().expect("frames");
            self.next = Some(first);
            self.lost_run = 0;
            return self.pull();
        };
        self.frames.retain(|n, _| *n >= next);
        if let Some((level, frame)) = self.frames.remove(&next) {
            self.next = Some(next + 1);
            self.lost_run = 0;
            return Next::Frame(level, frame);
        }
        if self.lost_run < CONCEAL_MAX && (!self.frames.is_empty() || self.lost_run < 2) {
            self.lost_run += 1;
            self.next = Some(next + 1);
            return Next::Lost;
        }
        self.next = None;
        self.lost_run = 0;
        Next::Silent
    }
}

/// What a speaker's sound and the game share.
struct SpeakerShared {
    jitter: Mutex<Jitter>,
    /// Left and right gains wanted (f32 bits).
    gains: [AtomicU32; 2],
    /// The level of the frame playing now (0 to 1, f32 bits).
    level: AtomicU32,
    stopped: AtomicBool,
}

/// A speaker heard (module notes).
struct Speaker {
    shared: Arc<SpeakerShared>,
    last_heard: f32,
    mouth: f32,
}

impl Drop for Speaker {
    fn drop(&mut self) {
        self.shared.stopped.store(true, Ordering::Relaxed);
    }
}

/// A speaker's sound: its frames decoded as they play, 16 kHz stereo, panned.
struct SpeakerSource {
    shared: Arc<SpeakerShared>,
    decoder: Option<opus_rs::OpusDecoder>,
    pcm: Vec<f32>,
    at: usize,
    right: bool,
    gains: [f32; 2],
}

impl SpeakerSource {
    fn refill(&mut self) {
        let next = self.shared.jitter.lock().unwrap_or_else(|e| e.into_inner()).pull();
        self.pcm.clear();
        self.pcm.resize(FRAME, 0.0);
        self.at = 0;
        let level = match (next, self.decoder.as_mut()) {
            (Next::Frame(level, bytes), Some(d)) => {
                if d.decode(&bytes, FRAME, &mut self.pcm).is_err() {
                    self.pcm.fill(0.0);
                }
                f32::from(level) / 255.0
            }
            (Next::Lost, Some(d)) => {
                if d.decode(&[], FRAME, &mut self.pcm).is_err() {
                    self.pcm.fill(0.0);
                }
                f32::from_bits(self.shared.level.load(Ordering::Relaxed)) * 0.7
            }
            _ => 0.0,
        };
        self.shared.level.store(level.to_bits(), Ordering::Relaxed);
    }
}

impl Iterator for SpeakerSource {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.shared.stopped.load(Ordering::Relaxed) {
            return None;
        }
        if !self.right && self.at >= self.pcm.len() {
            self.refill();
        }
        let s = self.pcm.get(self.at).copied().unwrap_or(0.0);
        let side = usize::from(self.right);
        // Each channel eases to its wanted gain over a few milliseconds (no clicks).
        let want = f32::from_bits(self.shared.gains[side].load(Ordering::Relaxed));
        self.gains[side] += (want - self.gains[side]) * 0.002;
        let v = s * self.gains[side];
        if self.right {
            self.at += 1;
        }
        self.right = !self.right;
        Some(v)
    }
}

impl rodio::Source for SpeakerSource {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> rodio::ChannelCount {
        NonZero::new(2).expect("two")
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        NonZero::new(RATE).expect("rate")
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

/// How loud a voice `d` units away is, with the server's voice range `range` (1 within
/// [`NEAR`], nothing at the range and past it) [design].
pub fn distance_gain(d: f32, range: f32) -> f32 {
    if !d.is_finite() || d >= range {
        return 0.0;
    }
    if d <= NEAR {
        return 1.0;
    }
    let x = 1.0 - (d - NEAR) / (range - NEAR).max(1.0);
    x * x
}

// ---- the plugin ---------------------------------------------------------------------------

pub struct VoiceChatPlugin;

impl Plugin for VoiceChatPlugin {
    fn build(&self, app: &mut App) {
        let settings = VoiceChatSettings::default();
        let devices = settings.devices.clone();
        let _ = std::thread::Builder::new().name("voice-devices".into()).spawn(move || {
            let found = input_devices();
            *devices.lock().unwrap_or_else(|e| e.into_inner()) = found;
        });
        app.insert_resource(settings).init_resource::<VoiceChat>().add_systems(Update, (capture, play).chain().in_set(crate::PlaySet::Input).after(crate::control::read_controls));
        register_settings(app);
    }
}

/// The microphone opened and closed, the gate set and the frames taken (module notes).
fn capture(mut vc: ResMut<VoiceChat>, settings: Res<VoiceChatSettings>, input: ControlInput, state: Res<State<PlayState>>, real: Res<Time<Real>>) {
    let vc = &mut *vc;
    let now = real.elapsed_secs_f64();
    let wanted = vc.server.is_some() && settings.mode != Mode::Off;
    // A failed microphone is tried again after a while; a changed choice opens anew.
    let failed = vc.capture.as_ref().and_then(|c| c.failed.lock().unwrap_or_else(|e| e.into_inner()).try_recv().ok());
    let stale = vc.capture.as_ref().is_some_and(|c| !wanted || c.mic != settings.mic);
    if let Some(e) = failed {
        warn!("voice chat: the microphone failed: {e} (tried again in {RETRY_SECS} s)");
        vc.capture = None;
        vc.failed_at = Some(now);
    } else if stale {
        info!("voice chat: the microphone is closed");
        vc.capture = None;
    }
    if wanted && vc.capture.is_none() && vc.failed_at.is_none_or(|t| now - t >= RETRY_SECS) {
        vc.failed_at = None;
        vc.capture = Some(Capture::start(&settings.mic));
    }
    let Some(c) = vc.capture.as_ref() else {
        vc.transmitting = false;
        vc.out.clear();
        return;
    };
    let playing = *state.get() == PlayState::Playing;
    let gate = match settings.mode {
        Mode::Off => false,
        Mode::PushToTalk => playing && input.pressed(Control::VoiceTalk),
        Mode::Open => true,
    };
    c.shared.gate.store(gate, Ordering::Relaxed);
    c.shared.open.store(settings.mode == Mode::Open, Ordering::Relaxed);
    c.shared.denoise.store(settings.denoise, Ordering::Relaxed);
    c.shared.sensitivity.store(settings.sensitivity.to_bits(), Ordering::Relaxed);
    let sending = c.shared.sending.load(Ordering::Relaxed) && gate;
    let mut taken = Vec::new();
    taken.extend(c.packets.lock().unwrap_or_else(|e| e.into_inner()).try_iter());
    if sending != vc.transmitting {
        info!("voice chat: this player {} talking", if sending { "starts" } else { "stops" });
        vc.transmitting = sending;
    }
    vc.counts.sent += taken.len() as u64;
    vc.out.extend(taken);
}

/// The frames heard into each speaker's sound, each speaker panned and faded for where it
/// is, and those heard of no more let go (module notes).
fn play(mut vc: ResMut<VoiceChat>, settings: Res<VoiceChatSettings>, audio: Option<Res<AudioOut>>, player: Option<Res<crate::player::Player>>, time: Res<Time>, real: Res<Time<Real>>) {
    let vc = &mut *vc;
    let now = time.elapsed_secs();
    let heard = std::mem::take(&mut vc.heard);
    let Some(range) = vc.server else {
        if !vc.speakers.is_empty() {
            info!("voice chat: off the server: {} speakers let go", vc.speakers.len());
            vc.speakers.clear();
        }
        return;
    };
    let Some(audio) = audio else { return };
    vc.counts.heard += heard.len() as u64;
    for (id, seq, level, frame) in heard {
        let speaker = vc.speakers.entry(id).or_insert_with(|| {
            let shared = Arc::new(SpeakerShared { jitter: Mutex::new(Jitter::default()), gains: [AtomicU32::new(0), AtomicU32::new(0)], level: AtomicU32::new(0), stopped: AtomicBool::new(false) });
            let decoder = opus_rs::OpusDecoder::new(RATE as i32, 1).map_err(|e| warn!("voice chat: no decoder for player {id}: {e}")).ok();
            audio.category_mixer(SoundCategory::Voice).add(SpeakerSource { shared: shared.clone(), decoder, pcm: Vec::new(), at: 0, right: false, gains: [0.0; 2] });
            info!("voice chat: player {id} is heard");
            Speaker { shared, last_heard: now, mouth: 0.0 }
        });
        speaker.last_heard = now;
        speaker.shared.jitter.lock().unwrap_or_else(|e| e.into_inner()).push(seq, level, frame);
    }
    let dt = time.delta_secs();
    let ease = (dt / MOUTH_EASE).min(1.0);
    for (id, s) in vc.speakers.iter_mut() {
        let gains = match (vc.mouths.get(id), player.as_deref()) {
            (Some(at), Some(p)) => {
                let eye = p.eye();
                let d = crate::sfx::heard_distance(eye, *at);
                let g = distance_gain(d, range) * settings.volume;
                let pan = crate::sfx::pan_gains(eye, p.heading, *at);
                [pan[0] * g, pan[1] * g]
            }
            _ => [0.0, 0.0],
        };
        for (k, g) in gains.into_iter().enumerate() {
            s.shared.gains[k].store(g.to_bits(), Ordering::Relaxed);
        }
        let level = f32::from_bits(s.shared.level.load(Ordering::Relaxed));
        s.mouth += (level - s.mouth) * ease;
    }
    vc.speakers.retain(|id, s| {
        let keep = now - s.last_heard < SPEAKER_GONE;
        if !keep {
            info!("voice chat: player {id} is heard no more");
        }
        keep
    });
    let rt = real.elapsed_secs_f64();
    if rt - vc.counts.since >= 60.0 {
        if vc.counts.sent > 0 || vc.counts.heard > 0 {
            info!("voice chat: the last minute: {} frames sent, {} heard, {} speakers now", vc.counts.sent, vc.counts.heard, vc.speakers.len());
        }
        vc.counts = Counts { since: rt, ..Counts::default() };
    }
}

// ---- the settings page ------------------------------------------------------------------

fn mode_names() -> Vec<String> {
    Mode::ALL.iter().map(|m| m.name().to_string()).collect()
}

fn take_mode(w: &mut World, text: &str) -> bool {
    match choice_of(text, &mode_names(), |v| choice_index(v, Mode::ALL.len())) {
        Some(i) => {
            w.resource_mut::<VoiceChatSettings>().mode = Mode::ALL[i];
            true
        }
        None => false,
    }
}

fn mic_names(w: &World) -> Vec<String> {
    let s = w.resource::<VoiceChatSettings>();
    let devices = s.devices.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut names = vec![DEFAULT_MIC.to_string()];
    names.extend(devices.iter().cloned());
    if !s.mic.is_empty() && !devices.contains(&s.mic) {
        names.push(s.mic.clone());
    }
    names
}

fn mic_chosen(w: &World) -> String {
    let m = &w.resource::<VoiceChatSettings>().mic;
    if m.is_empty() {
        DEFAULT_MIC.to_string()
    } else {
        m.clone()
    }
}

fn take_mic(w: &mut World, text: &str) -> bool {
    let text = text.trim();
    if text.is_empty() {
        return false;
    }
    w.resource_mut::<VoiceChatSettings>().mic = if text == DEFAULT_MIC { String::new() } else { text.to_string() };
    true
}

/// The Audio tab's Voice Chat rows (module notes; docs/settings-reference.md).
fn register_settings(app: &mut App) {
    let row = |key: &'static str, label: &'static str, note: &'static str| Setting { key, group: crate::audio_out::GROUP_SOUND, label, note, switches: "", get: |_| false, set: |_, _| {}, slider: None };
    add_choice_list(
        app,
        row("voice-chat", "Voice chat", "On a server that allows it: Push to Talk sends your voice while its key is held, Open Mic whenever you speak. Off: your microphone stays closed."),
        ChoiceList {
            names: |_| mode_names(),
            chosen: |w| w.resource::<VoiceChatSettings>().mode.name().to_string(),
            pick: take_mode,
            save: |w| w.resource::<VoiceChatSettings>().mode.name().to_string(),
            load: take_mode,
            ask_keep: false,
        },
    );
    add_choice_list(
        app,
        row("voice-chat-mic", "Microphone", "The microphone voice chat listens to. Default: the system's own."),
        ChoiceList { names: mic_names, chosen: mic_chosen, pick: take_mic, save: mic_chosen, load: take_mic, ask_keep: false },
    );
    add_setting(
        app,
        Setting {
            get: |w| w.resource::<VoiceChatSettings>().denoise,
            set: |w, on| w.resource_mut::<VoiceChatSettings>().denoise = on,
            ..row("voice-chat-denoise", "Noise suppression", "On: fans, keys and hum are taken out of your voice before it is sent. Off: it is sent as the microphone hears it.")
        },
    );
    let slider = |get: fn(&World) -> f32, set: fn(&mut World, f32)| Slider { get, set, min: 0.0, step: 0.05, shown: None };
    add_setting(
        app,
        Setting {
            slider: Some(slider(|w| w.resource::<VoiceChatSettings>().volume, |w, v| w.resource_mut::<VoiceChatSettings>().volume = v)),
            ..row("voice-chat-volume", "Voice chat volume", "How loud the other players' voices are, as a part of the Voice volume.")
        },
    );
    add_setting(
        app,
        Setting {
            slider: Some(slider(|w| w.resource::<VoiceChatSettings>().sensitivity, |w, v| w.resource_mut::<VoiceChatSettings>().sensitivity = v)),
            ..row("voice-chat-sensitivity", "Open mic sensitivity", "With Noise Suppression off, how faint a sound Open Mic sends: higher sends quieter speech, lower only loud speech.")
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(seq: u16) -> (u16, u8, Vec<u8>) {
        (seq, 100, vec![seq as u8; 3])
    }

    #[test]
    fn a_speaker_starts_after_three_frames_and_fills_one_lost() {
        let mut j = Jitter::default();
        for s in [10, 11] {
            let (q, l, f) = frame(s);
            j.push(q, l, f);
        }
        assert_eq!(j.pull(), Next::Silent, "two frames are not enough");
        for s in [12, 14] {
            let (q, l, f) = frame(s);
            j.push(q, l, f);
        }
        assert_eq!(j.pull(), Next::Frame(100, vec![10; 3]));
        assert_eq!(j.pull(), Next::Frame(100, vec![11; 3]));
        assert_eq!(j.pull(), Next::Frame(100, vec![12; 3]));
        assert_eq!(j.pull(), Next::Lost, "13 never came");
        assert_eq!(j.pull(), Next::Frame(100, vec![14; 3]));
        assert_eq!(j.pull(), Next::Lost);
        assert_eq!(j.pull(), Next::Lost);
        assert_eq!(j.pull(), Next::Silent, "dry: silent until three frames are in again");
    }

    #[test]
    fn numbers_wrap_and_late_frames_are_dropped() {
        let mut j = Jitter::default();
        for s in [65_534, 65_535, 0] {
            let (q, l, f) = frame(s);
            j.push(q, l, f);
        }
        assert_eq!(j.pull(), Next::Frame(100, vec![254; 3]));
        assert_eq!(j.pull(), Next::Frame(100, vec![255; 3]));
        j.push(65_533, 1, vec![9]);
        assert_eq!(j.pull(), Next::Frame(100, vec![0; 3]), "after 65535 comes 0; a late 65533 is dropped");
    }

    #[test]
    fn loudness_and_distance() {
        assert_eq!(level_of(&[0.0; 320]), 0);
        assert_eq!(level_of(&[1.0; 320]), 255);
        assert!((120..=135).contains(&level_of(&[0.03; 320])), "-30 dB is about half");
        assert_eq!(distance_gain(100.0, 2500.0), 1.0);
        assert_eq!(distance_gain(2500.0, 2500.0), 0.0);
        let mid = distance_gain(1300.0, 2500.0);
        assert!(mid > 0.1 && mid < 0.4, "{mid}");
    }

    #[test]
    fn the_resampler_keeps_the_rate() {
        let mut r = Resampler::new(44_100, 48_000);
        let mut out = Vec::new();
        for _ in 0..100 {
            r.run(&[0.5; 441], &mut out);
        }
        assert!((out.len() as i64 - 48_000).abs() <= 2, "{}", out.len());
        assert!(out.iter().all(|s| (s - 0.5).abs() < 1e-6));
    }
}
