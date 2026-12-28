//! The server's rules (docs/design/online-server.md §26.278): the page with a form for each
//! loot preset, merchant, event, safe zone, respawn point and capture point. They are rows of the server's own
//! files (`nvf_quests::rows`): a key that is not in a form's row is the server's default, which
//! the form shows, and a form writes only the keys its author touched.

use crate::app::{App, AMBER, RED};
use crate::form::{head, row};
use crate::windows::{For, Picker, Window};
use eframe::egui::{self, RichText};
use nvf_quests::check::span;
use nvf_quests::data::{Entry, What};
use nvf_quests::model::Lang;
use nvf_quests::rows::{self, Id, Row, Sort, KINDS, PLACES, SORTS};

/// The page's state.
pub struct Rules {
    pub on: bool,
    pub sort: Sort,
    picked: [Option<String>; KINDS],
    find: String,
    /// The name as it is being typed: it is given when the field is left.
    name: Option<(Id, String)>,
    /// What is typed to be added to a list, by the list.
    typed: std::collections::BTreeMap<&'static str, String>,
}

impl Default for Rules {
    fn default() -> Self {
        Rules { on: false, sort: Sort::Loot, picked: Default::default(), find: String::new(), name: None, typed: Default::default() }
    }
}

impl Rules {
    /// The row on the screen.
    pub fn picked(&self) -> Option<Id> {
        self.picked[self.sort as usize].clone().map(|n| (self.sort, n))
    }

    pub fn pick(&mut self, id: &Id) {
        self.sort = id.0;
        self.picked[id.0 as usize] = Some(id.1.clone());
        self.name = None;
    }
}

/// One line of a preset: what, how many, how likely.
struct Line {
    form: String,
    count: (u32, u32),
    chance: f32,
}

impl Line {
    fn of(text: &str) -> Line {
        let mut w = text.split_whitespace();
        let mut l = Line { form: w.next().unwrap_or_default().to_string(), count: (1, 1), chance: 100.0 };
        for w in w {
            match w.strip_suffix('%') {
                Some(c) => l.chance = c.parse().unwrap_or(l.chance),
                None => l.count = span(w).unwrap_or(l.count),
            }
        }
        l
    }

    fn text(&self) -> String {
        let chance = if self.chance < 100.0 { format!(" {}%", self.chance) } else { String::new() };
        format!("{} {}{chance}", self.form, span_text(self.count))
    }
}

fn span_text((a, b): (u32, u32)) -> String {
    if a == b { a.to_string() } else { format!("{a}-{b}") }
}

/// A number as the files have it: no more digits than are seen.
fn number(v: f64) -> String {
    let v = (v * 100.0).round() / 100.0;
    if v.fract() == 0.0 { format!("{v:.0}") } else { v.to_string() }
}

/// The least and the most of a count; whether it was changed.
fn count(ui: &mut egui::Ui, c: &mut (u32, u32), least: u32, to: &str) -> bool {
    let a = ui.add(egui::DragValue::new(&mut c.0).range(least..=10_000)).changed();
    ui.label(to);
    let b = ui.add(egui::DragValue::new(&mut c.1).range(least.max(1)..=10_000)).changed();
    if a {
        c.1 = c.1.max(c.0);
    } else if b {
        c.0 = c.0.min(c.1);
    }
    a || b
}

/// A yes or no of the files.
pub fn yes(row: &Row, key: &str, or: bool) -> bool {
    match row.text(key).to_ascii_lowercase().as_str() {
        "yes" | "on" | "true" | "1" => true,
        "no" | "off" | "false" | "0" => false,
        _ => or,
    }
}

/// The two parts of `<a>: <b>`.
fn pair(line: &str) -> (String, String) {
    let (a, b) = line.rsplit_once(':').unwrap_or((line, ""));
    (a.trim().to_string(), b.trim().to_string())
}

/// The words an event says, with those of the server's own [`events.rs`, `Rule::new`].
const SAYS: [(&str, &str, &str, &str); 5] = [
    ("say-warn", "Before it opens", "Перед открытием", "{name} opens in {minutes} min."),
    ("say-open", "As it opens", "При открытии", "{name} is open for {minutes} min: its guards and loot are back."),
    ("say-close-warn", "Before it closes", "Перед закрытием", "{name} closes in {minutes} min."),
    ("say-close", "As it closes", "При закрытии", "{name} is closed."),
    ("say-moved", "To those taken out", "Тем, кого вывели", "{name} closed: you were taken outside."),
];

const STATUS: [(&str, &str, &str); 5] =
    [("passed", "has ended", "закончилось"), ("running", "is on", "идёт"), ("never", "has not been yet", "ещё не было"), ("finished", "is over for good", "закончилось навсегда"), ("ended", "has ended, maybe for good", "закончилось (хоть навсегда)")];

impl App {
    pub fn sort_name(&self, s: Sort) -> &'static str {
        let (en, ru) = match s {
            Sort::Loot => ("Loot", "Лут"),
            Sort::Vendor => ("Merchants", "Торговцы"),
            Sort::Event => ("Events", "События"),
            Sort::Zone => ("Safe zones", "Safe zones"),
            Sort::Respawn => ("Respawn points", "Точки respawn"),
            Sort::Capture => ("Capture points", "Точки захвата"),
        };
        if self.words() == Lang::Ru { ru } else { en }
    }

    /// A rule as the lists of what changed name it.
    pub fn rule_called(&self, id: &Id) -> String {
        format!("{}: {}", self.sort_name(id.0), id.1)
    }

    /// Show the rule `id` on its page.
    pub fn show_rule(&mut self, id: &Id) {
        self.world.on = false;
        self.rules.on = true;
        self.rules.pick(id);
    }

    /// Whether the server's settings name a file for rules of this kind.
    pub fn kept_there(&self, s: Sort) -> bool {
        self.folder.package.sorts.contains(&s)
    }

    pub fn rules_page(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("rules").default_size(270.0).show(ui, |ui| self.rules_list(ui));
        egui::CentralPanel::default().show(ui, |ui| self.rule_form(ui));
    }

    fn rules_list(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            for s in SORTS {
                let text = RichText::new(self.sort_name(s));
                let text = if self.kept_there(s) { text } else { text.weak() };
                if ui.selectable_label(self.rules.sort == s, text).clicked() {
                    self.rules.sort = s;
                    self.rules.name = None;
                }
            }
        });
        let sort = self.rules.sort;
        if !self.kept_there(sort) {
            return;
        }
        let picked = self.rules.picked().filter(|id| self.book.rows.contains_key(id));
        ui.horizontal(|ui| {
            if ui.button(self.t("+ New", "+ Новый")).clicked() {
                let _ = self.new_rule(sort);
            }
            if ui.add_enabled(picked.is_some(), egui::Button::new(self.t("Copy", "Копия"))).clicked() {
                self.copy_rule();
            }
            if ui.add_enabled(picked.is_some(), egui::Button::new(self.t("Delete", "Удалить"))).clicked() {
                self.window = picked.clone().map(Window::DeleteRule);
            }
        });
        let hint = self.t("search", "поиск");
        ui.add(egui::TextEdit::singleline(&mut self.rules.find).hint_text(hint).desired_width(f32::INFINITY));
        ui.separator();
        let find = self.rules.find.to_lowercase();
        let mut pick = None;
        egui::ScrollArea::vertical().id_salt(("rules", sort as usize)).auto_shrink([false, false]).show(ui, |ui| {
            for (name, r) in rows::of(&self.book.rows, sort) {
                // By what is in it too: which preset has a Stimpak.
                if !find.is_empty() && !name.to_lowercase().contains(&find) && !r.keys.iter().any(|k| k[1..].iter().any(|v| v.to_lowercase().contains(&find))) {
                    continue;
                }
                let id = (sort, name.clone());
                let kept = self.folder.kept.rows.get(&id) == Some(r);
                let mut text = RichText::new(format!("{name}{}", if kept { "" } else { " *" }));
                if self.problems.iter().any(|p| p.error && p.row.as_ref() == Some(&id)) {
                    text = text.color(RED);
                }
                if ui.selectable_label(picked.as_ref() == Some(&id), text).clicked() {
                    pick = Some(id);
                }
            }
        });
        if let Some(id) = pick {
            self.rules.pick(&id);
        }
    }

    /// A free name for a new rule.
    pub fn new_rule_name(&self, sort: Sort) -> String {
        let (en, ru) = match sort {
            Sort::Loot => ("preset", "preset"),
            Sort::Vendor => ("merchant", "merchant"),
            Sort::Event => ("event", "event"),
            Sort::Zone => ("Safe zone", "Безопасная зона"),
            Sort::Respawn => ("Respawn point", "Точка respawn"),
            Sort::Capture => ("point", "point"),
        };
        // What players read is in their language.
        self.book.free_row(sort, if self.lang() == Lang::Ru { ru } else { en })
    }

    /// A new rule, on the page: which one.
    pub fn new_rule(&mut self, sort: Sort) -> Id {
        let name = self.new_rule_name(sort);
        let mut r = Row::default();
        match sort {
            Sort::Vendor => r.set("restock", "60"),
            Sort::Event => {
                for (k, v) in [("every", "120"), ("first", "5"), ("open", "30")] {
                    r.set(k, v);
                }
            }
            Sort::Zone => r.set("radius", "1000"),
            Sort::Capture => r = self.new_capture(&name),
            Sort::Loot | Sort::Respawn => {}
        }
        let id = (sort, name);
        self.add_rule(id.clone(), r);
        id
    }

    fn add_rule(&mut self, id: Id, mut r: Row) {
        if !id.0.one_word() {
            r.set("name", &id.1);
        }
        self.book.rows.insert(id.clone(), r);
        self.rules.pick(&id);
    }

    fn copy_rule(&mut self) {
        let Some(id) = self.rules.picked() else { return };
        let Some(mut r) = self.book.rows.get(&id).cloned() else { return };
        let name = self.book.free_row(id.0, &id.1);
        if id.0 == Sort::Capture {
            // Two cannot be at one terminal.
            PLACES.into_iter().for_each(|k| r.drop_key(k));
        }
        self.add_rule((id.0, name), r);
    }

    pub fn delete_rule_window(&mut self, ui: &mut egui::Ui, id: &Id) -> bool {
        let mut open = true;
        ui.heading(self.t("Delete it?", "Удалить?"));
        ui.label(self.rule_called(id));
        let users = self.goes_by(id);
        let boxes = self.boxes_of(id);
        if !users.is_empty() || !boxes.is_empty() {
            ui.label(RichText::new(self.t("These go by it, and lack it then:", "Им пользуются, и без него там будет ошибка:")).color(AMBER));
            for u in &users {
                ui.label(self.rule_called(u));
            }
            if !boxes.is_empty() {
                ui.label(format!("{}: {}", self.t("Containers", "Контейнеры"), boxes.len()));
            }
        }
        ui.horizontal(|ui| {
            if ui.button(RichText::new(self.t("Delete", "Удалить")).color(RED)).clicked() {
                if id.0 == Sort::Capture {
                    self.drop_capture(id);
                } else {
                    self.book.rows.remove(id);
                }
                self.rules.picked[id.0 as usize] = None;
                open = false;
            }
            if ui.button(self.t("Cancel", "Отмена")).clicked() {
                open = false;
            }
        });
        open
    }

    /// The rules that name the preset or the event `id`.
    fn goes_by(&self, id: &Id) -> Vec<Id> {
        let is = |n: &str| n.trim().eq_ignore_ascii_case(&id.1);
        let uses = |s: Sort, r: &Row| match (id.0, s) {
            (Sort::Loot, Sort::Vendor) => r.list("goods").iter().any(|g| is(g)),
            (Sort::Loot, Sort::Event) => r.list("loot").iter().any(|l| is(&pair(l).1)),
            (Sort::Loot, Sort::Capture) => is(r.text("loot")),
            (Sort::Event, Sort::Event) => r.list("needs").iter().any(|l| is(&pair(l).0)),
            _ => false,
        };
        self.book.rows.iter().filter(|(i, r)| uses(i.0, r)).map(|(i, _)| i.clone()).collect()
    }

    fn rule_form(&mut self, ui: &mut egui::Ui) {
        let sort = self.rules.sort;
        if !self.kept_there(sort) {
            ui.add_space(20.0);
            let why = if self.remote() && self.there.version == 0 {
                self.t("The server has not been asked yet: press Take from the server", "Сервер ещё не ответил: нажми «Взять с сервера»").to_string()
            } else if !self.remote() && !self.folder.place.server {
                self.t("These are rules of a server: name its folder or address in the settings", "Это правила сервера: укажи в настройках его папку или адрес").to_string()
            } else {
                format!("{}\n\n{} = '{}'\n\n{}", self.t("The server keeps no such rules: its settings name no file for them. Its owner writes this line in server\\server.toml, puts the file there (the build has a template of the same name) and restarts the server once:", "Сервер пока не ведёт такие правила: в его настройках не указан файл. Владелец один раз пишет эту строку в server\\server.toml, кладёт рядом файл (шаблон с таким именем есть в сборке) и делает restart:"), sort.key(), sort.template(), self.t("After that they are changed here with no restart.", "После этого всё меняется здесь, уже без restart."))
            };
            ui.label(why);
            return;
        }
        let Some(id) = self.rules.picked().filter(|id| self.book.rows.contains_key(id)) else {
            ui.centered_and_justified(|ui| ui.label(self.t("Choose one on the left, or make a new one", "Выбери слева или создай новый")));
            return;
        };
        let was = self.book.rows[&id].clone();
        let mut r = was.clone();
        let (mut to, mut act) = (None, None);
        egui::ScrollArea::vertical().id_salt(("rule", sort as usize, &id.1)).auto_shrink([false, false]).show(ui, |ui| {
            ui.push_id((sort as usize, &id.1), |ui| {
                ui.add_space(4.0);
                to = self.rule_name(ui, &id);
                match sort {
                    Sort::Loot => self.loot_form(ui, &mut r),
                    Sort::Vendor => self.vendor_form(ui, &id, &mut r),
                    Sort::Event => self.event_form(ui, &id, &mut r),
                    Sort::Zone | Sort::Respawn => self.spot_form(ui, sort, &mut r),
                    Sort::Capture => self.capture_fields(ui, &mut r, &mut act),
                }
                self.users(ui, &id);
            });
            ui.add_space(20.0);
        });
        // A pick from the game's data goes into the book itself.
        if r != was && self.book.rows.get(&id) == Some(&was) {
            self.book.rows.insert(id.clone(), r);
        }
        if let Some(act) = act {
            self.capture_act(&id, act);
        }
        if let Some(to) = to {
            let name = self.book.rename_row(&id, &to);
            self.rules.pick(&(sort, name));
        }
    }

    /// The name, given when the field is left; the new one then.
    pub fn rule_name(&mut self, ui: &mut egui::Ui, id: &Id) -> Option<String> {
        let mut text = self.rules.name.take().filter(|(i, _)| i == id).map_or_else(|| id.1.clone(), |(_, t)| t);
        let r = row(ui, self.t("Name", "Название"), |ui| ui.add(egui::TextEdit::singleline(&mut text).char_limit(70).desired_width(ui.available_width().clamp(100.0, 300.0))));
        let about = match id.0 {
            Sort::Loot => self.t("One word. Merchants, events and containers go by it", "Одно слово. По нему пресет выбирают торговцы, события и контейнеры"),
            Sort::Vendor => self.t("One word, for the command `restock <name>`. The rule named default is for every merchant no other rule names", "Одно слово, для команды `restock <имя>`. Правило с именем default действует на всех торговцев, которых нет в других правилах"),
            Sort::Event => self.t("One word, for the command `event open <name>` and the scripts", "Одно слово, для команды `event open <имя>` и скриптов"),
            Sort::Zone => self.t("Players see it as they enter", "Игроки видят его, когда входят"),
            Sort::Respawn => self.t("Players see it while they wait to come back", "Игроки видят его, пока ждут возвращения"),
            Sort::Capture => self.capture_about(),
        };
        let about = RichText::new(about).weak().small();
        if ui.available_width() < 400.0 {
            // Beside the view there is no room for it in the second column.
            ui.label(about);
        } else {
            row(ui, "", |ui| ui.label(about));
        }
        if r.lost_focus() && text.trim() != id.1 && !text.trim().is_empty() {
            return Some(text);
        }
        if r.has_focus() {
            self.rules.name = Some((id.clone(), text));
        }
        None
    }

    fn users(&mut self, ui: &mut egui::Ui, id: &Id) {
        if !matches!(id.0, Sort::Loot | Sort::Event) {
            return;
        }
        head(ui, self.t("Who goes by it", "Кто им пользуется"));
        let users = self.goes_by(id);
        let boxes = self.boxes_of(id);
        if users.is_empty() && boxes.is_empty() {
            ui.label(RichText::new(self.t("nobody yet", "пока никто")).weak());
        }
        for u in users {
            if ui.link(self.rule_called(&u)).clicked() {
                self.rules.pick(&u);
            }
        }
        for b in boxes {
            if ui.link(format!("{} {}", self.t("container", "контейнер"), self.chest_called(&b))).on_hover_text(self.t("See it on the page World", "Показать на вкладке «Мир»")).clicked() {
                self.show_chest(&b);
            }
        }
    }

    /// The containers put into the world that the preset `id` fills.
    fn boxes_of(&self, id: &Id) -> Vec<String> {
        if id.0 == Sort::Loot { self.book.by_loot(&id.1).map(|c| c.id.clone()).collect() } else { Vec::new() }
    }

    fn seek(&mut self, ui: &mut egui::Ui, text: &str, to: For) {
        let hint = self.t("The game's data is not read: set its folder in the settings", "Данные игры не прочитаны: укажи папку в настройках");
        if ui.add_enabled(self.game.is_some(), egui::Button::new(text)).on_disabled_hover_text(hint).clicked() {
            self.window = Some(Window::Pick(Picker::new(to)));
        }
    }

    /// A field for what the search does not find (a placed reference, a plugin's number);
    /// what was typed once it is added.
    pub fn type_in(&mut self, ui: &mut egui::Ui, list: &'static str, hint: &str) -> Option<String> {
        let text = self.rules.typed.entry(list).or_default();
        let r = ui.add(egui::TextEdit::singleline(text).id_salt(list).hint_text(hint).desired_width(230.0));
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let ok = !text.trim().is_empty();
        if (ui.add_enabled(ok, egui::Button::new("+")).clicked() || enter) && ok {
            return Some(std::mem::take(text).trim().to_string());
        }
        None
    }

    /// The game's name of a record, weak beside its Editor ID.
    fn told(&self, ui: &mut egui::Ui, edid: &str, whats: &[What]) {
        let name = self.game.as_ref().and_then(|g| g.find(edid)).filter(|e| whats.contains(&e.what)).map(|e| e.name.as_str()).unwrap_or_default();
        if name.is_empty() {
            ui.label(edid);
        } else {
            ui.label(name);
            ui.label(RichText::new(edid).weak());
        }
    }

    /// The Editor IDs of `key`, each with its name and a way out.
    fn ids(&mut self, ui: &mut egui::Ui, r: &mut Row, key: &str, whats: &[What]) {
        let mut list = r.list(key).to_vec();
        let mut out = None;
        for (i, v) in list.iter().enumerate() {
            row(ui, "", |ui| {
                if ui.push_id((key, i), |ui| ui.button("x")).inner.clicked() {
                    out = Some(i);
                }
                self.told(ui, v, whats);
            });
        }
        if let Some(i) = out {
            list.remove(i);
            r.set_list(key, list);
        }
    }

    fn loot_form(&mut self, ui: &mut egui::Ui, r: &mut Row) {
        head(ui, self.t("What falls out", "Что выпадает"));
        let mut picks = span(r.text("picks"));
        row(ui, self.t("How it rolls", "Как выпадает"), |ui| {
            let mut some = picks.is_some();
            let a = ui.selectable_value(&mut some, false, self.t("each line by its own chance", "каждая строка по своему шансу")).changed();
            let b = ui.selectable_value(&mut some, true, self.t("only a few lines", "только несколько строк")).changed();
            if a || b {
                picks = some.then_some((2, 4));
                r.set("picks", &picks.map(span_text).unwrap_or_default());
            }
            if let Some(p) = &mut picks {
                if count(ui, p, 0, "-") {
                    r.set("picks", &span_text(*p));
                }
            }
        });
        if picks.is_some() {
            row(ui, "", |ui| ui.label(RichText::new(self.t("The chances are weights then: a line with 40% comes twice as often as one with 20%", "Проценты тогда работают как веса: строка с 40% выпадает вдвое чаще, чем с 20%")).weak().small()));
        }
        let mut lines: Vec<Line> = r.list("items").iter().map(|t| Line::of(t)).collect();
        let (mut touched, mut out) = (None, None);
        ui.add_space(4.0);
        egui::Grid::new("items").num_columns(4).striped(true).spacing([12.0, 4.0]).show(ui, |ui| {
            for text in [self.t("Item", "Предмет"), self.t("How many", "Сколько"), if picks.is_some() { self.t("Weight", "Вес") } else { self.t("Chance", "Шанс") }, ""] {
                ui.label(RichText::new(text).weak().small());
            }
            ui.end_row();
            for (i, l) in lines.iter_mut().enumerate() {
                ui.push_id(i, |ui| ui.horizontal(|ui| self.told(ui, &l.form, &[What::Item, What::List])));
                let a = ui.push_id(("n", i), |ui| ui.horizontal(|ui| count(ui, &mut l.count, 0, "-")).inner).inner;
                let b = ui.push_id(("c", i), |ui| ui.add(egui::DragValue::new(&mut l.chance).range(0.0..=100.0).suffix("%").speed(0.5).max_decimals(1)).changed()).inner;
                if a || b {
                    touched = Some(i);
                }
                if ui.push_id(("x", i), |ui| ui.button("x")).inner.clicked() {
                    out = Some(i);
                }
                ui.end_row();
            }
        });
        // Only the line that was touched is written anew.
        let mut list = r.list("items").to_vec();
        if let Some(i) = touched {
            list[i] = lines[i].text();
            r.set_list("items", list);
        } else if let Some(i) = out {
            list.remove(i);
            r.set_list("items", list);
        }
        ui.horizontal(|ui| {
            self.seek(ui, self.t("+ Item…", "+ Предмет…"), For::LootItem);
            self.seek(ui, self.t("+ A list of the game…", "+ Список игры…"), For::LootList);
            let hint = self.t("Editor ID", "Editor ID");
            if let Some(t) = self.type_in(ui, "items", hint) {
                let mut list = r.list("items").to_vec();
                list.push(Line::of(&t).text());
                r.set_list("items", list);
            }
        });
        head(ui, self.t("Containers of the world", "Контейнеры в мире"));
        ui.label(RichText::new(self.t("A container whose Editor ID begins so (its own, or its kind's) holds this preset. Merchants and events do not need it", "Контейнер, у которого так начинается Editor ID (свой или вида), наполняется этим пресетом. Для торговцев и событий это не нужно")).weak().small());
        self.ids(ui, r, "containers", &[What::Container]);
        row(ui, "", |ui| {
            self.seek(ui, self.t("+ Kind of container…", "+ Вид контейнера…"), For::LootBox);
            let hint = self.t("the Editor ID's beginning", "начало Editor ID");
            if let Some(t) = self.type_in(ui, "containers", hint) {
                self.add_value(r, "containers", &t);
            }
        });
    }

    fn add_value(&self, r: &mut Row, key: &str, v: &str) {
        let mut list = r.list(key).to_vec();
        if !list.iter().any(|l| l.eq_ignore_ascii_case(v)) {
            list.push(v.to_string());
            r.set_list(key, list);
        }
    }

    /// A preset to choose.
    pub fn preset(&self, ui: &mut egui::Ui, salt: &str, now: &str) -> Option<String> {
        let mut pick = None;
        egui::ComboBox::from_id_salt(salt).width(200.0).selected_text(now).show_ui(ui, |ui| {
            for (n, _) in rows::of(&self.book.rows, Sort::Loot) {
                if ui.selectable_label(n.eq_ignore_ascii_case(now), n).clicked() {
                    pick = Some(n.clone());
                }
            }
        });
        pick
    }

    fn vendor_form(&mut self, ui: &mut egui::Ui, id: &Id, r: &mut Row) {
        // The older spelling of the key is the same to the server.
        let key = if r.has("merchants") { "merchants" } else { "merchant" };
        if !id.1.eq_ignore_ascii_case("default") {
            head(ui, self.t("Whose goods", "Чей товар"));
            self.ids(ui, r, key, &[What::Npc, What::Creature, What::Container]);
            row(ui, "", |ui| {
                self.seek(ui, self.t("+ Merchant…", "+ Торговец…"), For::Merchant);
                let hint = self.t("reference or plugin.esp:number", "ссылка или plugin.esp:номер");
                if let Some(t) = self.type_in(ui, "merchant", hint) {
                    self.add_value(r, key, &t);
                }
            });
        }
        head(ui, self.t("Goods", "Товар"));
        let mut goods = r.list("goods").to_vec();
        let mut out = None;
        for (i, g) in goods.iter().enumerate() {
            row(ui, "", |ui| {
                if ui.push_id(("goods", i), |ui| ui.button("x")).inner.clicked() {
                    out = Some(i);
                }
                if ui.link(g).clicked() {
                    self.rules.pick(&(Sort::Loot, g.clone()));
                }
            });
        }
        if let Some(i) = out {
            goods.remove(i);
            r.set_list("goods", goods);
        }
        row(ui, "", |ui| {
            if let Some(p) = self.preset(ui, "add goods", self.t("+ Loot preset", "+ Пресет лута")) {
                self.add_value(r, "goods", &p);
            }
        });
        row(ui, "", |ui| {
            let mut keep = yes(r, "keep", true);
            if ui.checkbox(&mut keep, self.t("The game's own goods too", "Вместе с обычным товаром игры")).changed() {
                r.set("keep", if keep { "yes" } else { "no" });
            }
        });
        head(ui, self.t("Caps and prices", "Крышки и цены"));
        row(ui, self.t("Caps", "Крышки"), |ui| {
            let mut caps = span(r.text("caps"));
            let mut own = caps.is_some();
            if ui.checkbox(&mut own, "").changed() {
                caps = own.then_some((600, 900));
                r.set("caps", &caps.map(span_text).unwrap_or_default());
            }
            match &mut caps {
                Some(c) => {
                    if count(ui, c, 0, "-") {
                        r.set("caps", &span_text(*c));
                    }
                }
                None => {
                    ui.label(RichText::new(self.t("as in the game", "как в игре")).weak());
                }
            }
        });
        row(ui, self.t("Restocks", "Обновляется"), |ui| {
            let mut m: f64 = r.text("restock").parse().unwrap_or(0.0);
            let mut own = m > 0.0;
            if ui.checkbox(&mut own, "").changed() {
                m = if own { 60.0 } else { 0.0 };
                r.set("restock", &number(m));
            }
            if own {
                if ui.add(egui::DragValue::new(&mut m).range(0.5..=43200.0).suffix(self.t(" min", " мин")).max_decimals(1)).on_hover_text(self.t("Real minutes from one restock to the next", "Реальных минут от одного обновления товара до другого")).changed() {
                    r.set("restock", &number(m));
                }
            } else {
                ui.label(RichText::new(self.t("as in the game, twice a game week", "как в игре, дважды за игровую неделю")).weak());
            }
        });
        for (key, name, about) in [
            ("buy", self.t("Players pay", "Игрок платит"), self.t("The game's price times this", "Цена игры, умноженная на это число")),
            ("sell", self.t("Players are paid", "Игрок получает"), self.t("The game's price times this. Never more than buying costs", "Цена игры, умноженная на это число. Не больше, чем стоит покупка")),
        ] {
            row(ui, name, |ui| {
                let mut v: f64 = r.text(key).parse().unwrap_or(1.0);
                if ui.add(egui::DragValue::new(&mut v).range(0.0..=100.0).speed(0.01).prefix("x").max_decimals(2)).on_hover_text(about).changed() {
                    r.set(key, &number(v));
                }
            });
        }
        row(ui, "", |ui| {
            let mut present = yes(r, "present", false);
            let about = self.t("For one the game brings only with a quest or a scene (Trudy, for one)", "Для тех, кого игра выводит только по квесту или сцене (например, Труди)");
            if ui.checkbox(&mut present, self.t("Stands in the world from the start", "Стоит в мире с самого начала")).on_hover_text(about).changed() {
                r.set("present", if present { "yes" } else { "" });
            }
        });
    }

    fn event_form(&mut self, ui: &mut egui::Ui, id: &Id, r: &mut Row) {
        row(ui, self.t("In the chat", "В чате"), |ui| {
            let mut t = r.text("name").to_string();
            if ui.add(egui::TextEdit::singleline(&mut t).hint_text(self.t("the dungeon's own name", "название подземелья")).desired_width(300.0)).changed() {
                // While it is typed the space at its end stays.
                if t.is_empty() { r.drop_key("name") } else { r.put("name", vec![t]) }
            }
        });
        head(ui, self.t("When", "Когда"));
        let waits = !r.list("needs").is_empty();
        if !waits {
            self.minutes(ui, r, "every", (self.t("Opens every", "Открывается каждые"), ""), 120.0, 1.0);
        }
        let first = if waits { (self.t("After that, in", "После этого через"), "") } else { (self.t("The first time in", "Первый раз через"), self.t("from the server's start", "от запуска сервера")) };
        self.minutes(ui, r, "first", first, 5.0, 0.0);
        self.minutes(ui, r, "open", (self.t("Is open for", "Открыто"), ""), 30.0, 0.5);
        self.minute_list(ui, r, "warn", self.t("Warns to open in", "До открытия за"), "10, 5, 1");
        self.minute_list(ui, r, "close-warn", self.t("Warns to close in", "До закрытия за"), "5, 1");
        row(ui, self.t("How many times", "Сколько раз"), |ui| {
            let mut n: u32 = r.text("times").parse().unwrap_or(0);
            let mut some = n > 0;
            let a = ui.selectable_value(&mut some, false, self.t("without end", "без конца")).changed();
            let b = ui.selectable_value(&mut some, true, self.t("only", "только")).changed();
            if a || b {
                n = u32::from(some);
            }
            let c = some && ui.add(egui::DragValue::new(&mut n).range(1..=1000)).changed();
            if a || b || c {
                r.set("times", &if n == 0 { String::new() } else { n.to_string() });
            }
        });
        self.needs(ui, id, r);
        self.dungeon(ui, r);
        head(ui, self.t("What the chat says", "Что говорит чат"));
        ui.label(RichText::new(self.t("{name} and {minutes} are filled in. An empty line is not said", "{name} и {minutes} подставятся сами. Пустая строка не говорится")).weak().small());
        for (key, en, ru, own) in SAYS {
            row(ui, self.t(en, ru), |ui| {
                let mut t = if r.has(key) { r.text(key).to_string() } else { own.to_string() };
                if ui.add(egui::TextEdit::singleline(&mut t).id_salt(key).desired_width((ui.available_width() - 90.0).clamp(200.0, 520.0))).changed() {
                    r.put(key, vec![t]);
                }
                if r.has(key) && ui.button(self.t("As it was", "Как было")).on_hover_text(own).clicked() {
                    r.drop_key(key);
                }
            });
        }
    }

    pub fn minutes(&self, ui: &mut egui::Ui, r: &mut Row, key: &str, (before, after): (&str, &str), or: f64, least: f64) {
        row(ui, before, |ui| {
            let mut m: f64 = r.text(key).parse().unwrap_or(or);
            if ui.add(egui::DragValue::new(&mut m).range(least..=43200.0).suffix(self.t(" min", " мин")).max_decimals(1)).changed() {
                r.set(key, &number(m));
            }
            ui.label(after);
        });
    }

    /// Minutes in a line; `or`: the server's own.
    fn minute_list(&self, ui: &mut egui::Ui, r: &mut Row, key: &str, label: &str, or: &str) {
        row(ui, label, |ui| {
            let id = ui.scope_id().with(key);
            let now = if r.has(key) { r.list(key).join(", ") } else { or.to_string() };
            // As it is typed: "10, " is no list yet.
            let mut t = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| now.clone());
            let f = ui.add(egui::TextEdit::singleline(&mut t).id_salt(key).hint_text(self.t("nothing is said", "без предупреждений")).desired_width(140.0));
            ui.label(self.t("min", "мин"));
            if f.has_focus() {
                ui.data_mut(|d| d.insert_temp(id, t));
            } else {
                ui.data_mut(|d| d.remove::<String>(id));
                if f.lost_focus() && t != now {
                    let list = t.split([',', ' ']).filter_map(|w| w.trim().parse::<f64>().ok()).filter(|m| *m > 0.0 && m.is_finite()).map(number).collect();
                    r.put(key, list);
                }
            }
        });
    }

    /// The other events it waits for.
    fn needs(&mut self, ui: &mut egui::Ui, id: &Id, r: &mut Row) {
        head(ui, self.t("After other events", "После других событий"));
        let others: Vec<String> = rows::of(&self.book.rows, Sort::Event).map(|(n, _)| n.clone()).filter(|n| *n != id.1).collect();
        let mut list = r.list("needs").to_vec();
        let mut changed = false;
        let mut out = None;
        for (i, l) in list.iter_mut().enumerate() {
            let (mut who, mut how) = pair(l);
            row(ui, "", |ui| {
                ui.push_id(("needs", i), |ui| {
                    if ui.button("x").clicked() {
                        out = Some(i);
                    }
                    egui::ComboBox::from_id_salt("who").selected_text(who.clone()).show_ui(ui, |ui| {
                        for o in &others {
                            changed |= ui.selectable_value(&mut who, o.clone(), o).changed();
                        }
                    });
                    let word = |w: &str| STATUS.iter().find(|s| s.0 == w).map_or(w.to_string(), |s| self.t(s.1, s.2).to_string());
                    egui::ComboBox::from_id_salt("how").width(190.0).selected_text(word(&how)).show_ui(ui, |ui| {
                        for (w, ..) in STATUS {
                            changed |= ui.selectable_value(&mut how, w.to_string(), word(w)).changed();
                        }
                    });
                });
            });
            *l = format!("{who}: {how}");
        }
        if let Some(i) = out {
            list.remove(i);
            changed = true;
        }
        row(ui, "", |ui| {
            if ui.add_enabled(!others.is_empty(), egui::Button::new(self.t("+ Event", "+ Событие"))).clicked() {
                list.push(format!("{}: passed", others[0]));
                changed = true;
            }
        });
        if changed {
            r.set_list("needs", list);
        }
        ui.label(RichText::new(self.t("With one here it has no schedule: it opens when all these come true", "Если здесь что-то есть, расписания нет: событие откроется, когда всё это сбудется")).weak().small());
    }

    fn dungeon(&mut self, ui: &mut egui::Ui, r: &mut Row) {
        head(ui, self.t("The dungeon", "Подземелье"));
        for (key, name, hint, about) in [
            ("door", self.t("Its door", "Дверь"), self.t("none: only words", "нет: только слова"), self.t("The door outside: its Editor ID, or plugin.esp:number for one without. It is shut until the event", "Дверь снаружи: Editor ID или plugin.esp:номер, если Editor ID нет. До события она заперта")),
            ("cell", self.t("The cell", "Ячейка"), self.t("where the door leads", "куда ведёт дверь"), self.t("An interior's Editor ID", "Editor ID помещения")),
        ] {
            row(ui, name, |ui| {
                let mut t = r.text(key).to_string();
                if ui.add(egui::TextEdit::singleline(&mut t).id_salt(key).hint_text(hint).desired_width(260.0)).on_hover_text(about).changed() {
                    r.set(key, &t);
                }
            });
        }
        if r.text("door").is_empty() {
            return;
        }
        row(ui, self.t("Those inside", "Кто внутри"), |ui| {
            let mut stay = r.text("on-close").eq_ignore_ascii_case("stay");
            let a = ui.selectable_value(&mut stay, false, self.t("are taken out as it closes", "выводятся при закрытии")).changed();
            let b = ui.selectable_value(&mut stay, true, self.t("stay and may leave", "остаются и могут выйти")).changed();
            if a || b {
                r.set("on-close", if stay { "stay" } else { "out" });
            }
        });
        row(ui, "", |ui| {
            let mut reset = yes(r, "reset", true);
            if ui.checkbox(&mut reset, self.t("Guards, loot and locks are back at each opening", "При каждом открытии охрана, лут и замки как новые")).changed() {
                r.set("reset", if reset { "on" } else { "off" });
            }
        });
        let mut list = r.list("loot").to_vec();
        let (mut out, mut changed) = (None, false);
        for (i, l) in list.iter_mut().enumerate() {
            let (box_, preset) = pair(l);
            row(ui, if i == 0 { self.t("Loot", "Лут") } else { "" }, |ui| {
                ui.push_id(("loot", i), |ui| {
                    if ui.button("x").clicked() {
                        out = Some(i);
                    }
                    if let Some(p) = self.preset(ui, "preset", &preset) {
                        *l = format!("{box_}: {p}");
                        changed = true;
                    }
                    ui.label(self.t("in", "в"));
                    self.told(ui, &box_, &[What::Container]);
                });
            });
        }
        if let Some(i) = out {
            list.remove(i);
            changed = true;
        }
        if changed {
            r.set_list("loot", list);
        }
        row(ui, "", |ui| {
            let some = rows::of(&self.book.rows, Sort::Loot).next().is_some();
            ui.add_enabled_ui(some, |ui| {
                self.seek(ui, self.t("+ Kind of container…", "+ Вид контейнера…"), For::EventBox);
                let hint = self.t("container or plugin.esp:number", "контейнер или plugin.esp:номер");
                if let Some(t) = self.type_in(ui, "loot", hint) {
                    self.fill_box(r, &t);
                }
            });
        });
    }

    /// A container of the dungeon, with the first preset until another is chosen.
    fn fill_box(&self, r: &mut Row, what: &str) {
        let Some(first) = rows::of(&self.book.rows, Sort::Loot).next().map(|(n, _)| n.clone()) else { return };
        let mut list = r.list("loot").to_vec();
        list.push(format!("{what}: {first}"));
        r.set_list("loot", list);
    }

    fn spot_form(&mut self, ui: &mut egui::Ui, sort: Sort, r: &mut Row) {
        head(ui, self.t("Where", "Где"));
        let mut kinds = vec![("point", self.t("a point of the editor", "точка редактора")), ("place", self.t("a reference of the game", "ссылка игры"))];
        if sort == Sort::Zone {
            kinds.push(("cell", self.t("a whole cell", "вся ячейка")));
        }
        let salt = ui.scope_id().with("on");
        let chosen = kinds.iter().map(|k| k.0).find(|k| r.has(k)).or_else(|| ui.data(|d| d.get_temp::<&'static str>(salt))).unwrap_or("point");
        let mut on = chosen;
        row(ui, self.t("It stands on", "Привязана к"), |ui| {
            for (k, name) in &kinds {
                ui.selectable_value(&mut on, k, *name);
            }
        });
        if on != chosen {
            for (k, _) in &kinds {
                r.drop_key(k);
            }
            if on == "cell" {
                r.drop_key("radius");
            } else if sort == Sort::Zone && !r.has("radius") {
                r.set("radius", "1000");
            }
            ui.data_mut(|d| d.insert_temp(salt, on));
        }
        if on == "point" {
            let mut p = r.text("point").to_string();
            self.point(ui, &mut p);
            if p != r.text("point") {
                r.set("point", &p);
            }
        } else {
            let (hint, about) = if on == "cell" {
                ("GSProspectorSaloonInterior", self.t("An interior's Editor ID, or an outdoor cell's", "Editor ID помещения или ячейки снаружи"))
            } else {
                ("GSMailboxREF", self.t("A placed reference: its Editor ID or its number in the load order", "Размещённая ссылка: Editor ID или номер в load order"))
            };
            row(ui, "Editor ID", |ui| {
                let mut t = r.text(on).to_string();
                if ui.add(egui::TextEdit::singleline(&mut t).hint_text(hint).desired_width(260.0)).on_hover_text(about).changed() {
                    r.set(on, &t);
                }
            });
        }
        if sort == Sort::Zone && on != "cell" {
            row(ui, self.t("Radius", "Радиус"), |ui| {
                let mut some = r.has("radius");
                // A reference may be a box drawn in the G.E.C.K., which has its own size.
                if on == "place" && ui.checkbox(&mut some, "").on_hover_text(self.t("Without a radius the zone is the reference's own box", "Без радиуса зона займёт собственный объём ссылки (trigger box)")).changed() {
                    r.set("radius", if some { "1000" } else { "" });
                }
                if some || on == "point" {
                    let mut n: i64 = r.text("radius").parse().unwrap_or(500);
                    if ui.add(egui::DragValue::new(&mut n).range(1..=100_000).speed(10.0)).on_hover_text(self.t("In the game's units: 100 is about a metre and a half", "В единицах игры: 100 это примерно полтора метра")).changed() {
                        r.set("radius", &n.to_string());
                    }
                }
            });
            row(ui, "", |ui| ui.label(RichText::new(self.t("No player can hurt another there. NPCs still fight", "Внутри игроки не могут ранить друг друга. NPC по-прежнему дерутся")).weak().small()));
        }
        if sort == Sort::Respawn {
            row(ui, "", |ui| ui.label(RichText::new(self.t("A dead player comes back at the nearest of these points", "Убитый игрок возвращается на ближайшую из этих точек")).weak().small()));
        }
    }

    /// Put what was picked for a rule where it was asked for; false: it is something else's.
    pub fn picked_rule(&mut self, to: For, e: &Entry) -> bool {
        if !matches!(to, For::LootItem | For::LootList | For::LootBox | For::Merchant | For::EventBox) {
            return false;
        }
        let Some(id) = self.rules.picked() else { return true };
        let Some(mut r) = self.book.rows.get(&id).cloned() else { return true };
        match to {
            For::LootItem | For::LootList => {
                let mut list = r.list("items").to_vec();
                list.push(format!("{} 1", e.edid));
                r.set_list("items", list);
            }
            For::LootBox => self.add_value(&mut r, "containers", &e.edid),
            For::Merchant => {
                let key = if r.has("merchants") { "merchants" } else { "merchant" };
                self.add_value(&mut r, key, &e.edid);
            }
            _ => self.fill_box(&mut r, &e.edid),
        }
        self.book.rows.insert(id, r);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_of_a_preset_is_the_same_after_its_fields() {
        for t in ["Caps001 15-60 70%", "Stimpak 1", "RadX 2 12.5%"] {
            assert_eq!(Line::of(t).text(), t);
        }
        assert_eq!(Line::of("Stimpak").text(), "Stimpak 1");
        assert_eq!((number(60.0), number(0.8), number(1.255)), ("60".into(), "0.8".into(), "1.25".into()));
    }

    #[test]
    fn rules_are_made_picked_for_and_kept() {
        let dir = std::env::temp_dir().join(format!("nvf-editor-rules-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("server/scripts/quests")).unwrap();
        std::fs::write(dir.join("server/scripts/quests/package.toml"), "enabled = true\n").unwrap();
        std::fs::write(dir.join("server/scripts/quests/main.luau"), "nvf.files").unwrap();
        std::fs::write(dir.join("server/server.toml"), "scripts = 'scripts'\nloot = 'loot.toml'\nvendors = 'vendors.toml'\n").unwrap();
        // The editor beside a server takes it for its own.
        let mut a = App::new(dir.clone());
        assert!(a.kept_there(Sort::Loot) && !a.kept_there(Sort::Event));
        a.rules.on = true;
        a.new_rule(Sort::Loot);
        let e = |what, edid: &str| Entry { what, sig: *b"MISC", edid: edid.into(), name: "X".into(), plugin: "FalloutNV.esm".into(), form: 7, placed: true };
        a.picked(For::LootItem, &e(What::Item, "Stimpak"));
        a.new_rule(Sort::Vendor);
        a.picked(For::Merchant, &e(What::Npc, "GSChet"));
        let chet = a.rules.picked().unwrap();
        a.book.rows.get_mut(&chet).unwrap().set_list("goods", vec!["preset".into()]);
        assert_eq!(a.goes_by(&(Sort::Loot, "preset".into())), std::slice::from_ref(&chet));
        a.save();
        assert!(a.said.as_ref().unwrap().0 && a.said.as_ref().unwrap().1.contains("rules reload"), "{:?} {:?}", a.said, a.problems);
        assert_eq!(std::fs::read_to_string(dir.join("server/vendors.toml")).unwrap(), "[merchant]\nrestock = 60\nmerchant = 'GSChet'\ngoods = ['preset']\n");
        let name = a.book.rename_row(&(Sort::Loot, "preset".into()), "chet goods");
        assert_eq!((name.as_str(), a.book.rows[&chet].text("goods")), ("chet-goods", "chet-goods"));
        a.save();
        assert_eq!(std::fs::read_to_string(dir.join("server/loot.toml")).unwrap(), "[chet-goods]\nitems = [\n  'Stimpak 1',\n]\n");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
