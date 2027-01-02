//! What is on screen, as text an agent can read and point at.
use super::Read;
use crate::team::proposal::visible;
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    ops::Range,
    sync::Arc,
};

/// The most one answer holds.
const LINES: usize = 200;
const LETTERS: usize = 20_000;
const CUT: &str = "The app has more than was read, so something missing here may exist.\n";

/// Menu items that reach past the app: other apps, the whole screen, the
/// microphone or the clipboard. The last one quits an app that may be a
/// person's.
const BEYOND: [&str; 16] = [
    "alternateArrangeInFront:",
    "arrangeInFront:",
    "copy:",
    "cut:",
    "forwardContextMenuAction:",
    "hideOtherApplications:",
    "orderFrontCharacterPalette:",
    "paste:",
    "pasteAndMatchStyle:",
    "pasteAsPlainText:",
    "showWritingTools:",
    "startDictation:",
    "toggleFullScreen:",
    "toggleFullScreenMode:",
    "unhideAllApplications:",
    "terminate:",
];

/// What pressing can mean, best first.
pub const PRESS: [&str; 4] = ["Press", "Confirm", "Pick", "Open"];

/// One part of a window as the system describes it. Roles, kinds and actions
/// keep their macOS names, without the "AX".
#[derive(Clone, Default)]
pub struct Part {
    /// Where the desk keeps it until the next look.
    pub at: usize,
    /// The system's number for it, the same in every look.
    pub key: usize,
    pub role: String,
    pub kind: String,
    pub id: String,
    pub name: String,
    pub value: Option<String>,
    pub disabled: bool,
    pub selected: bool,
    pub expanded: bool,
    pub selectable: bool,
    /// Another process draws it, such as the file panels of macOS. Without a
    /// role it belongs to another app, and nothing was asked of that.
    pub foreign: bool,
    pub does: Vec<String>,
    /// Who opens its context menu.
    pub menu: Option<usize>,
    /// The system's number for a window.
    pub window: u32,
    /// How many rows of a list are selected, if it tells.
    pub picked: Option<usize>,
    /// Children that were left out.
    pub more: usize,
    pub kids: Vec<Part>,
}

impl Part {
    pub fn can(&self, action: &str) -> bool {
        self.does.iter().any(|a| a == action)
    }

    pub fn takes_text(&self) -> bool {
        matches!(self.role.as_str(), "TextField" | "TextArea" | "ComboBox")
    }

    pub fn takes_number(&self) -> bool {
        matches!(self.role.as_str(), "Slider" | "Incrementor")
    }

    pub fn popup(&self) -> bool {
        matches!(self.role.as_str(), "PopUpButton" | "MenuButton")
    }

    pub fn secret(&self) -> bool {
        self.kind == "SecureTextField"
    }

    fn usable(&self) -> bool {
        !self.disabled && self.control()
    }

    /// It can be used, though perhaps not right now.
    fn control(&self) -> bool {
        !(self.foreign || self.secret())
            && (self.selectable
                || self.takes_text()
                || self.takes_number()
                || self.can("ShowMenu")
                || PRESS.iter().any(|a| self.can(a)))
    }

    /// It holds entries, and each is about something else. SwiftUI has a role of
    /// its own for one that grows while somebody scrolls.
    fn lists(&self) -> bool {
        ["List", "Table", "Outline", "Grid"].contains(&self.role.as_str())
            || self.role.starts_with("OpaqueProvider")
    }

    /// It only holds others, so it gets no line.
    pub fn layout(&self) -> bool {
        const ROLES: [&str; 10] = [
            "",
            "Cell",
            "Group",
            "Image",
            "LayoutArea",
            "LayoutItem",
            "RadioGroup",
            "ScrollArea",
            "SplitGroup",
            "Unknown",
        ];
        self.name.is_empty() && !self.usable() && ROLES.contains(&self.role.as_str())
    }

    /// It is there for one question, and the next one looks the same.
    fn asks(&self) -> bool {
        ["Sheet", "Popover"].contains(&self.role.as_str())
            || ["ApplicationDialog", "ApplicationAlertDialog"].contains(&self.kind.as_str())
    }

    /// Whether choosing this menu item stays inside the app. Items that macOS
    /// adds by itself start in one of two ways, such as saved passwords or a
    /// web search. So does every item of a popup.
    pub fn choice(&self) -> bool {
        let id = self.id.as_str();
        let added = id.starts_with('_') || id.starts_with("WKMenuItemIdentifier");
        let own = !added || id == "_popUpItemAction:";
        own && !self.foreign && !self.name.is_empty() && !BEYOND.contains(&id)
    }

    fn word(&self) -> String {
        let word = match (self.role.as_str(), self.kind.as_str()) {
            (_, "SecureTextField") => "password field",
            (_, "SearchField") => "search field",
            (_, "CloseButton") => "close button",
            ("RadioButton", "TabButton") => "tab",
            ("StaticText", _) => "text",
            ("TextField" | "TextArea" | "ComboBox", _) => "field",
            ("PopUpButton", _) => "popup",
            ("CheckBox", _) => "checkbox",
            ("WebArea", _) => "page",
            // "DisclosureTriangle" reads as "disclosure triangle". An app can
            // give any text for a role, also one with a line break.
            (role, _) => {
                let mut word = String::new();
                for c in role.chars().filter(char::is_ascii_alphabetic).take(40) {
                    if c.is_uppercase() && !word.is_empty() {
                        word.push(' ');
                    }
                    word.extend(c.to_lowercase());
                }
                return word;
            }
        };
        word.into()
    }

    /// What sets it apart from others in the same place.
    fn words(&self) -> impl Iterator<Item = &str> {
        let value = self
            .value
            .as_deref()
            .filter(|_| self.takes_text() && self.name.is_empty());
        let words = [&self.name, value.unwrap_or_default()];
        words.into_iter().filter(|w| !w.is_empty())
    }

    /// What it is and what it is called.
    pub fn label(&self, longest: usize) -> String {
        let mut checked = HashMap::new();
        self.label_with(longest, &mut checked)
    }

    fn label_with(&self, longest: usize, checked: &mut HashMap<char, bool>) -> String {
        match self.name.as_str() {
            "" => self.word(),
            name => format!(
                "{} {}",
                self.word(),
                quote_with(name, longest, |c| cached(checked, c))
            ),
        }
    }

    fn describe(&self, longest: usize, checked: &mut HashMap<char, bool>) -> String {
        let value = self.value.as_deref().unwrap_or_default();
        let state = match (self.role.as_str(), value) {
            ("CheckBox" | "RadioButton" | "DisclosureTriangle", "0") => " off".into(),
            ("CheckBox" | "RadioButton" | "DisclosureTriangle", "1") => " on".into(),
            ("CheckBox" | "RadioButton" | "DisclosureTriangle", _) => " mixed".into(),
            // The value of a heading is its level.
            ("StaticText" | "Heading", _) => String::new(),
            _ if self.secret() || value == self.name && !self.takes_text() => String::new(),
            (_, "") if !self.takes_text() => String::new(),
            _ => format!(" = {}", quote_with(value, longest, |c| cached(checked, c))),
        };
        let marks = [
            (self.selected, " selected"),
            (self.expanded, " expanded"),
            (self.disabled, " disabled"),
        ];
        let marks: String = marks.iter().filter(|m| m.0).map(|m| m.1).collect();
        self.label_with(longest, checked) + &state + &marks
    }

    /// What the part itself says: its text when it is static, else its name.
    fn spoken(&self) -> &str {
        match self.value.as_deref().filter(|v| !v.is_empty()) {
            Some(text) if self.role == "StaticText" => text,
            _ => &self.name,
        }
    }

    /// The text inside, without what belongs to a control of its own.
    fn texts(kids: &[Part], to: &mut Vec<String>) {
        for kid in kids {
            if kid.foreign || kid.usable() {
                continue;
            }
            if kid.role == "StaticText" {
                let text = kid.spoken();
                if !text.is_empty() && !to.iter().any(|t| t == text) {
                    to.push(text.into());
                }
            } else {
                Self::texts(&kid.kids, to);
            }
        }
    }

    /// The first text in here, also what a field holds.
    fn first(&self) -> Option<&str> {
        if self.foreign {
            return None;
        }
        let own = match self.role.as_str() {
            "StaticText" => Some(self.spoken()).filter(|v| !v.is_empty()),
            _ if self.takes_text() => self.value.as_deref().filter(|v| !v.is_empty()),
            _ => None,
        };
        own.or_else(|| self.kids.iter().find_map(Part::first))
    }

    /// All that is called something in here. A list in it is left out, because
    /// its entries come and go, and so are buttons if there is anything else,
    /// because pressing one can change its name.
    fn says<'a>(&'a self, buttons: bool, to: &mut Vec<&'a str>) {
        if self.foreign || self.lists() || !buttons && self.role.ends_with("Button") {
            return;
        }
        let text = self.spoken();
        if !text.is_empty() {
            to.push(text);
        }
        self.kids.iter().for_each(|k| k.says(buttons, to));
    }

    /// Nothing that a password field holds gets into an answer or a reference.
    fn hush(&mut self) {
        if self.secret() {
            (self.value, self.does, self.kids, self.more) = (None, vec![], vec![], 0);
        }
        self.kids.iter_mut().for_each(Part::hush);
    }

    /// A row seldom has a context menu of its own. The list around it does, or
    /// a text inside it. Gives back the first one in here.
    fn lend_menu(&mut self, list: Option<usize>) -> Option<usize> {
        if self.foreign || self.secret() {
            return None;
        }
        let own = self.can("ShowMenu").then_some(self.at);
        let pass = if self.lists() { own } else { own.or(list) };
        let mut inside = None;
        for kid in &mut self.kids {
            inside = inside.or(kid.lend_menu(pass));
        }
        self.menu = if self.role == "Row" {
            own.or(list).or(inside)
        } else {
            own
        };
        own.or(inside)
    }

    fn cancel(self) -> Option<Part> {
        if self.id == "CancelButton" {
            return Some(self);
        }
        self.kids.into_iter().find_map(Part::cancel)
    }

    fn menus<'a>(&'a self, to: &mut Vec<&'a Part>) {
        match self.role.as_str() {
            _ if self.foreign => (),
            "Menu" => to.push(self),
            _ => self.kids.iter().for_each(|k| k.menus(to)),
        }
    }
}

/// What tells an entry of a list from the others, a row from a row and a sheet
/// from the next one: all it says. An entry without words, or a button that
/// stands in the list without a box, goes by what is around it, up to others of
/// its kind. A number changes while an entry stays the same, so it counts only
/// where an entry starts.
fn entry(kids: &[Part], at: usize) -> String {
    let (kid, mut words) = (&kids[at], vec![]);
    let mut first = None;
    if kid.role == "Row" || !kid.usable() {
        kid.says(false, &mut words);
        // What a field holds can be all that tells. In a sheet it is what
        // somebody is typing.
        first = if kid.asks() {
            words.first().copied()
        } else {
            kid.first()
        };
    }
    if first.is_none() && words.is_empty() && !kid.asks() {
        let other = |k: &&Part| k.role != kid.role;
        let before = kids[..at].iter().rev().skip_while(|k| !other(k));
        let after = kids[at + 1..].iter().skip_while(|k| !other(k));
        before
            .take_while(other)
            .for_each(|k| k.says(false, &mut words));
        words.push("");
        after
            .take_while(other)
            .for_each(|k| k.says(false, &mut words));
        kid.says(true, &mut words);
    }
    let words = json!(words).to_string().replace(char::is_numeric, "");
    reference(&format!("{first:?}{words}"))
}

fn cached(checked: &mut HashMap<char, bool>, c: char) -> bool {
    *checked
        .entry(c)
        .or_insert_with(|| visible(c.encode_utf8(&mut [0; 4])))
}

fn quote_with(text: &str, longest: usize, mut check: impl FnMut(char) -> bool) -> String {
    let plain = |c: &char| c.is_ascii() && !c.is_ascii_control();
    let shown: Vec<char> = text
        .replace(['\u{2028}', '\u{2029}'], "\n")
        .chars()
        .filter(|c| plain(c) || check(*c))
        .collect();
    let end = shown.len().min(longest);
    let quoted = json!(shown[..end].iter().collect::<String>()).to_string();
    match shown.len() - end {
        0 => quoted,
        rest => format!("{quoted} and {rest} more characters"),
    }
}

/// On one line and in quotes, so that text on screen can never pass for
/// another line of an answer. Two characters break a line without being a line
/// break for a program.
pub fn quote(text: &str, longest: usize) -> String {
    let mut checked = HashMap::new();
    quote_with(text, longest, |c| cached(&mut checked, c))
}

/// A short name for one place in a window. It follows from what is there, so
/// nothing has to be remembered, and a control that changed or moved to
/// another row gets another one.
pub fn reference(place: &str) -> String {
    let letter = |b: &u8| b"abcdefghijkmnpqrstuvwxyz23456789"[usize::from(b % 32)] as char;
    let name: String = Sha256::digest(place).iter().take(5).map(letter).collect();
    format!("@{name}")
}

/// What a desk found in an app.
#[derive(Default)]
pub struct Look {
    pub windows: Vec<Part>,
    pub menus: Vec<Part>,
    /// The app is in front of all others.
    pub front: bool,
    /// Its windows are not on screen at all.
    pub hidden: bool,
    /// The app has more than was read.
    pub cut: bool,
    /// The app is not running any more.
    pub quit: bool,
}

impl Look {
    /// Every open menu of the app.
    pub fn open(&self) -> Vec<&Part> {
        let mut open = vec![];
        self.windows.iter().for_each(|w| w.menus(&mut open));
        open
    }
}

pub struct Line {
    depth: usize,
    text: String,
    pub place: String,
    pub reference: String,
    pub part: Part,
}

/// What stands around a control when an agent reads it: the words of the closest part of the
/// window that says something, and how many parts out from the control that is.
pub type Beside = (usize, Arc<Vec<String>>);

/// The same, one line for each part that says or does something.
pub struct View {
    pub lines: Vec<Line>,
    /// Menu items, only when they were asked for.
    items: Vec<Line>,
    /// Which lines belong to one part of a window.
    parts: Vec<Range<usize>>,
    titles: Vec<String>,
    /// What the rows that are selected are called, and the first text in each.
    chosen: Vec<String>,
    /// The keys of the menus that are open.
    pub open: Vec<usize>,
    /// How to look again, to compare the same lists.
    pub again: Read,
    /// Whether it shows the chat that the pool names.
    pub chat: bool,
    pub front: bool,
    pub hidden: bool,
    pub quit: bool,
    cut: bool,
    longest: usize,
    checked: HashMap<char, bool>,
}

impl View {
    pub fn new(mut look: Look, longest: usize) -> Self {
        let all = look.windows.iter_mut().chain(&mut look.menus);
        all.for_each(Part::hush);
        let mut view = View {
            lines: vec![],
            items: vec![],
            parts: vec![],
            titles: look
                .menus
                .iter()
                .filter(|m| !m.foreign)
                .map(|m| m.name.clone())
                .collect(),
            chosen: vec![],
            open: look.open().iter().map(|m| m.key).collect(),
            again: Read::Short,
            chat: false,
            front: look.front,
            hidden: look.hidden,
            quit: look.quit,
            cut: look.cut,
            longest,
            checked: HashMap::new(),
        };
        for mut window in look.windows {
            window.lend_menu(None);
            let place = window.window.to_string();
            view.add(window, 0, &place, &[]);
        }
        look.menus.into_iter().for_each(|m| view.add_menu(m, ""));
        refer(&mut view.lines, &view.parts);
        refer(&mut view.items, &[]);
        view
    }

    fn quote(&self, text: &str, longest: usize, extra: &mut HashMap<char, bool>) -> String {
        quote_with(text, longest, |c| {
            self.checked
                .get(&c)
                .copied()
                .unwrap_or_else(|| cached(extra, c))
        })
    }

    fn line(&mut self, depth: usize, place: String, part: Part) -> Line {
        let text = part.describe(self.longest, &mut self.checked);
        Line {
            depth,
            text: format!("{:1$}{2}", "", depth * 2, text),
            place,
            reference: String::new(),
            part,
        }
    }

    fn note(&mut self, depth: usize, text: &str, place: String, part: Part) {
        let mut line = self.line(depth, place, part);
        line.text += text;
        self.lines.push(line);
    }

    fn add(&mut self, mut part: Part, mut depth: usize, place: &str, said: &[String]) {
        if part.foreign {
            // A file panel shows whatever the person has. Backing out is safe.
            let text = match part.role.as_str() {
                "" => "a part of another app, not for agents",
                _ => "a panel of macOS, only for a person",
            };
            let theirs = Part {
                foreign: true,
                ..Part::default()
            };
            self.note(depth, text, String::new(), theirs);
            if let Some(cancel) = part
                .cancel()
                .filter(|part| part.role == "Button" && part.can("Press"))
            {
                let cancel = Part {
                    at: cancel.at,
                    role: "Button".into(),
                    name: "Cancel".into(),
                    disabled: cancel.disabled,
                    does: vec!["Press".into()],
                    ..Part::default()
                };
                self.add(cancel, depth + 1, place, &[]);
            }
            return;
        }
        let mut kids = std::mem::take(&mut part.kids);
        let hidden = match part.role.as_str() {
            "ScrollBar" | "Splitter" | "Column" | "ValueIndicator" | "GrowArea" | "Ruler" => true,
            "MenuItem" => !part.choice(),
            "StaticText" => {
                part.name = part
                    .value
                    .take()
                    .filter(|v| !v.is_empty())
                    .unwrap_or(part.name);
                part.name.is_empty() || !part.usable() && said.contains(&part.name)
            }
            _ => ["ZoomButton", "FullScreenButton", "MinimizeButton"].contains(&part.kind.as_str()),
        };
        if hidden {
            return;
        }
        // A row or a button without a name goes by the text inside it. A list
        // does not, because each text in it can be a choice of its own. Nor does
        // a field, because that text is what somebody typed.
        let mut told = vec![part.name.clone(), part.value.clone().unwrap_or_default()];
        if part.role == "Row" && part.selected {
            let mut inside = vec![];
            Part::texts(&kids, &mut inside);
            self.chosen.push(part.name.clone());
            self.chosen.extend(inside.into_iter().next());
        }
        let lists = part.lists();
        let holds = lists || part.takes_text() || matches!(part.role.as_str(), "Menu" | "TabGroup");
        if part.name.is_empty() && !holds && (part.role == "Row" || part.usable()) {
            told.clear();
            Part::texts(&kids, &mut told);
            part.name = told.join(", ");
        }
        let more = part.more;
        let start = self.lines.len();
        let mut here = place.to_owned();
        let only_layout = part.layout();
        if !only_layout {
            here += "/";
            if part.role == "Window" {
                // What blocks the window is what matters most.
                kids.sort_by_key(|k| k.role != "Sheet");
            } else if part.role != "WebArea" {
                // The titles of windows and pages are left out, because they
                // change while the controls inside stay the same. So do numbers.
                let name = part.name.replace(char::is_numeric, "");
                here += &format!("{} {name}", part.word());
            }
            let line = self.line(depth, here.clone(), part);
            self.lines.push(line);
            depth += 1;
        }
        let place = |(at, kid): (usize, &Part)| {
            let holds = lists && !kid.lists() && (kid.usable() || !kid.kids.is_empty());
            match holds || kid.role == "Row" || kid.asks() {
                true => format!("{here}/{}", entry(&kids, at)),
                false => here.clone(),
            }
        };
        let places: Vec<_> = kids.iter().enumerate().map(place).collect();
        for (kid, place) in kids.into_iter().zip(places) {
            self.add(kid, depth, &place, if only_layout { said } else { &told });
        }
        if more > 0 {
            let rest = Part {
                more,
                ..Part::default()
            };
            let text = format!("{more} more here, use find");
            self.note(depth, &text, here + "/", rest);
        }
        self.parts.push(start..self.lines.len());
    }

    fn add_menu(&mut self, mut part: Part, path: &str) {
        if part.foreign {
            return;
        }
        let kids = std::mem::take(&mut part.kids);
        if part.role == "Menu" {
            return kids.into_iter().for_each(|k| self.add_menu(k, path));
        }
        // Without its items a menu was only read for its title.
        if !part.choice() || part.role == "MenuBarItem" && kids.is_empty() {
            return;
        }
        if !path.is_empty() {
            part.name = format!("{path} > {}", part.name);
        }
        if kids.is_empty() {
            let line = self.line(0, format!("menu {}", part.name), part);
            self.items.push(line);
        } else {
            kids.into_iter().for_each(|k| self.add_menu(k, &part.name));
        }
    }

    fn texts(&self) -> Vec<&str> {
        self.lines.iter().map(|l| l.text.as_str()).collect()
    }

    pub fn same(&self, other: &View) -> bool {
        self.lines.len() == other.lines.len()
            && self
                .lines
                .iter()
                .zip(&other.lines)
                .all(|(a, b)| a.text == b.text)
    }

    /// Nothing to read yet, or a web page that has not arrived.
    pub fn loading(&self) -> bool {
        self.lines.is_empty()
            || self.lines.iter().enumerate().any(|(i, l)| {
                let inside = self.lines.get(i + 1).is_some_and(|n| n.depth > l.depth);
                l.part.role == "WebArea" && !inside
            })
    }

    /// Only empty windows. Most apps fill them soon, but some never tell what
    /// they show.
    pub fn bare(&self) -> bool {
        let frame = |p: &Part| p.role == "Window" || p.kind == "CloseButton";
        self.lines.iter().all(|l| frame(&l.part))
    }

    pub fn has(&self, role: &str) -> bool {
        self.lines.iter().any(|l| l.part.role == role)
    }

    /// How many windows the app shows. A talk needs exactly one.
    pub fn windows(&self) -> usize {
        self.lines
            .iter()
            .filter(|l| l.depth == 0 && l.part.role == "Window")
            .count()
    }

    /// Whether a chat with this name is open: a heading, the title of a window or the row that is
    /// selected says so. A count of what is new can stand beside the name there, in brackets. Any
    /// other number tells two chats apart. A window that is called like its app says nothing.
    pub fn in_chat(&self, name: &str, app: &str) -> bool {
        let plain = |text: &str| {
            let words: Vec<_> = text.split_whitespace().collect();
            words.join(" ").to_lowercase()
        };
        let bare = |text: &str| text.trim_matches(|c: char| !c.is_alphanumeric()).to_owned();
        let app = plain(app);
        let titles = self.lines.iter().map(|l| &l.part);
        let titles = titles.filter(|p| match p.role.as_str() {
            "Window" => bare(uncounted(&plain(&p.name))) != bare(&app),
            role => role == "Heading",
        });
        let titles = titles.map(|p| &p.name).chain(&self.chosen);
        let mut titles = titles.map(|title| plain(title)).filter(|t| !t.is_empty());
        let name = plain(name);
        let short = bare(&name);
        titles.any(|t| t == name || !short.is_empty() && bare(uncounted(&t)) == short)
    }

    /// The first window, and whether another process draws something in it or
    /// puts a window of its own into the app.
    pub fn window(&self) -> Option<(&Part, bool)> {
        let at = self.lines.iter().position(|l| l.part.role == "Window")?;
        let mut inside = self.lines[at + 1..].iter().take_while(|l| l.depth > 0);
        let panel = inside.any(|l| l.part.foreign)
            || self.lines.iter().any(|l| l.depth == 0 && l.part.foreign);
        Some((&self.lines[at].part, panel))
    }

    /// The lines around one, from the inside out.
    fn around(&self, at: usize) -> impl Iterator<Item = usize> {
        let mut depth = self.lines[at].depth;
        (0..at).rev().filter(move |i| {
            let outside = self.lines[*i].depth < depth;
            depth = depth.min(self.lines[*i].depth);
            outside
        })
    }

    /// What is said in one part of the window. Controls are called the same on every page, and a
    /// number changes while the page stays, so neither counts. A row can be used and says who it is.
    fn said(&self, part: &Range<usize>) -> Vec<String> {
        let says = |l: &&Line| {
            let role = l.part.role.as_str();
            role == "Row" || ["StaticText", "Heading"].contains(&role) && !l.part.control()
        };
        let lines = self.lines[part.clone()].iter().filter(says);
        let words = lines.map(|l| l.part.name.replace(char::is_numeric, ""));
        let words = words.map(|w| w.trim().to_owned());
        words.filter(|w| w.contains(char::is_alphabetic)).collect()
    }

    /// The parts of the window around a line, from the inside out.
    fn holding(&self, at: usize) -> impl Iterator<Item = (usize, &Range<usize>)> {
        let parts = self.parts.iter().enumerate();
        parts.filter(move |(_, part)| part.contains(&at))
    }

    /// Whether some of the words that stood around this line are still there.
    pub fn still(&self, at: usize, (out, words): &Beside) -> bool {
        let part = self.holding(at).take(out + 1).last();
        let now = part.map_or(vec![], |(_, part)| self.said(part));
        words.is_empty() || words.iter().any(|word| now.contains(word))
    }

    /// Keep what stands around each reference in this answer, which an agent reads now. After a
    /// call it also knows what changed around those that it had `before`.
    pub fn give(&self, answer: &str, before: Option<&View>, given: &mut HashMap<String, Beside>) {
        let read = answer
            .split_whitespace()
            .filter(|word| word.starts_with('@'));
        let read: HashSet<_> = read.collect();
        let old = before.map_or(&[][..], |view| &view.lines).iter();
        let old = old.enumerate().map(|(at, l)| (l.reference.as_str(), at));
        let old: HashMap<_, _> = old.collect();
        let mut said = HashMap::<usize, Arc<Vec<String>>>::new();
        for (at, line) in self.lines.iter().enumerate() {
            let name = line.reference.as_str();
            let knew = || {
                let (view, at) = before.zip(old.get(name))?;
                Some(view.still(*at, given.get(name)?))
            };
            if name.is_empty() || !read.contains(name) && knew() != Some(true) {
                continue;
            }
            let mut around = self.holding(at).map(|(nth, part)| {
                let said = said.entry(nth);
                said.or_insert_with(|| self.said(part).into()).clone()
            });
            let words = around.by_ref().enumerate().find(|(_, w)| !w.is_empty());
            drop(around);
            given.insert(name.into(), words.unwrap_or_default());
        }
    }

    /// Where a line of this view stands.
    pub fn at(&self, line: &Line) -> usize {
        let at = self.lines.iter().position(|l| std::ptr::eq(l, line));
        // A menu item stands in no part of a window.
        at.unwrap_or(self.lines.len())
    }

    /// Whether a web page shows this line.
    pub fn in_page(&self, line: &Line) -> bool {
        let mut around = self.around(self.at(line));
        around.any(|i| self.lines[i].part.role == "WebArea")
    }

    /// The row with this reference, if no other in its list is selected. It has
    /// to be itself, unless the list selects nothing and the menu is its own.
    pub fn alone(&self, reference: &str) -> Option<&Part> {
        let lines = &self.lines;
        let at = lines.iter().position(|l| l.reference == reference)?;
        // In a tree a row can stand in another one, and a row can hold a list.
        let holds = |i: &usize| lines[*i].part.lists() || lines[*i].depth == 0;
        let list = |at: usize| self.around(at).find(holds);
        let all = list(at)?;
        let count = |what: fn(&Part) -> bool| {
            let fits = |i: &usize| what(&lines[*i].part) && list(*i) == Some(all);
            (0..lines.len()).filter(fits).count()
        };
        let rows = count(|p| p.role == "Row" && p.selected);
        // One that was not read can be selected too.
        let more = count(|p| p.more > 0);
        let selected = lines[all].part.picked.unwrap_or(rows + more).max(rows);
        let part = &lines[at].part;
        let enough = selected == 1 && part.selected;
        (enough || selected == 0 && part.menu >= Some(part.at)).then_some(part)
    }

    /// Lines with this text, with what is inside and beside them and where they
    /// are. Beside means in the same small part of the window, or close by.
    pub fn matching(&self, text: &str) -> Vec<&str> {
        let text = text.to_lowercase();
        let mut extra = HashMap::new();
        // A line escapes quotes and cuts long text, so what it shows counts in full.
        let mut has = |l: &Line| {
            let fits = |t: &str| t.to_lowercase().contains(&text);
            // A reference is not on screen, so only a text with its mark can mean one.
            let shown = match text.contains('@') {
                true => l.text.as_str(),
                false => l.text.strip_suffix(&l.reference).unwrap_or(&l.text),
            };
            fits(shown)
                || fits(&l.part.name)
                || l.part.value.as_deref().is_some_and(|v| {
                    fits(v) && l.text.contains(&self.quote(v, self.longest, &mut extra))
                })
        };
        let mut keep = vec![false; self.lines.len()];
        for (i, line) in self.lines.iter().enumerate() {
            if !has(line) {
                continue;
            }
            let inside = self.lines[i + 1..]
                .iter()
                .take_while(|l| l.depth > line.depth);
            keep[i..=i + inside.count()].fill(true);
            // The parts inside another one come before it.
            let mut around = self.parts.iter().filter(|p| p.contains(&i) && p.len() > 1);
            let beside = match around.next() {
                Some(part) if part.len() <= 10 => part.clone(),
                Some(part) => {
                    let window = around.next_back().unwrap_or(part);
                    i.saturating_sub(2).max(window.start)..window.end.min(i + 3)
                }
                None => i..i + 1,
            };
            keep[beside].fill(true);
            self.around(i).for_each(|above| keep[above] = true);
        }
        let found = self
            .lines
            .iter()
            .zip(keep)
            .filter(|(_, k)| *k)
            .map(|(l, _)| l);
        found
            .chain(self.items.iter().filter(|l| has(l)))
            .map(|l| l.text.as_str())
            .collect()
    }

    pub fn show(&self, find: Option<&str>) -> String {
        if self.quit {
            return "The app has quit.\n".into();
        }
        let lines = find.map_or_else(|| self.texts(), |text| self.matching(text));
        let mut extra = HashMap::new();
        let mut text = match (lines.is_empty(), find) {
            (true, Some(find)) => format!(
                "Nothing here contains {}.\n",
                self.quote(find, 80, &mut extra)
            ),
            (true, None) => "No window to read. The app may still be starting, or its window is \
                             on another desktop.\n"
                .into(),
            _ => list(&lines, "", " Use find to see them."),
        };
        if find.is_none() && !self.titles.is_empty() {
            let titles: Vec<_> = self
                .titles
                .iter()
                .map(|t| self.quote(t, 80, &mut extra))
                .collect();
            text += &format!("menus: {}\n", titles.join(", "));
        }
        if self.cut {
            text += CUT;
        }
        text
    }

    /// The one control an agent means, if it is here and can be used.
    pub fn target(&self, target: &str) -> Result<Option<&Line>> {
        if target.is_empty() {
            return Ok(None);
        }
        let name = || self.quote(target, 80, &mut HashMap::new());
        let means = |l: &&Line| match target.starts_with('@') {
            true => l.reference == target,
            false => (l.part.role != "StaticText" || l.part.usable()) && l.part.name == target,
        };
        let show = |found: &[&Line]| {
            let lines: Vec<_> = found.iter().take(10).map(|l| l.text.trim()).collect();
            list(&lines, "", "")
        };
        let found: Vec<_> = self.lines.iter().chain(&self.items).filter(means).collect();
        // One that is off right now can be the one that is meant.
        let count = found.iter().filter(|l| l.part.control()).count();
        let usable: Vec<_> = found.iter().copied().filter(|l| l.part.usable()).collect();
        let none = usable.is_empty();
        let found = if none { found } else { usable };
        let line = match found[..] {
            [line] if none || count == 1 => line,
            [] => {
                let last = format!(" > {target}");
                let items = self.items.iter();
                let items: Vec<_> = items.filter(|l| l.part.name.ends_with(&last)).collect();
                ensure!(
                    items.is_empty(),
                    "{} is only in a menu. Use its whole name or its reference:\n{}",
                    name(),
                    show(&items)
                );
                return Ok(None);
            }
            _ => {
                let hint = if none {
                    "None can be used right now:"
                } else {
                    "Use a reference, such as these:"
                };
                let off = match count.saturating_sub(found.len()) {
                    0 => String::new(),
                    off => format!(", and {off} of them can't be used right now"),
                };
                bail!(
                    "{} fits {} controls{off}. {hint}\n{}",
                    name(),
                    count.max(found.len()),
                    show(&found)
                )
            }
        };
        ensure!(
            !line.part.secret(),
            "{} is a password field. Only a person fills it in.",
            name()
        );
        ensure!(!line.part.disabled, "{} is disabled right now.", name());
        ensure!(
            line.part.usable(),
            "{} can't be pressed or filled in.",
            name()
        );
        ensure!(
            !self.cut || target.starts_with('@'),
            "Not all of the app was read, so more may be called {}. Use a reference.",
            name()
        );
        Ok(Some(line))
    }

    /// What is different in a later view.
    pub fn changes(&self, after: &View) -> String {
        if after.quit {
            return after.show(None);
        }
        let nothing = self.same(after);
        let mut text = if nothing {
            "Nothing changed in its windows.\n".into()
        } else {
            let mut seen =
                HashMap::<&str, [usize; 2]>::with_capacity(self.lines.len().max(after.lines.len()));
            for (i, view) in [self, after].into_iter().enumerate() {
                for line in &view.lines {
                    seen.entry(&line.text).or_default()[i] += 1;
                }
            }
            let moved = !self
                .lines
                .iter()
                .map(|l| l.text.as_str())
                .filter(|t| seen[t] == [1, 1])
                .eq(after
                    .lines
                    .iter()
                    .map(|l| l.text.as_str())
                    .filter(|t| seen[t] == [1, 1]));
            let gone: Vec<_> = self
                .lines
                .iter()
                .filter_map(|l| {
                    let left = &mut seen.get_mut(l.text.as_str()).expect("counted")[1];
                    if *left > 0 {
                        *left -= 1;
                        None
                    } else {
                        Some(l.text.as_str())
                    }
                })
                .collect();
            let new: Vec<_> = after
                .lines
                .iter()
                .filter_map(|l| {
                    let left = &mut seen.get_mut(l.text.as_str()).expect("counted")[0];
                    if *left > 0 {
                        *left -= 1;
                        None
                    } else {
                        Some(l.text.as_str())
                    }
                })
                .collect();
            let mut text = match gone.len() {
                0..=20 => list(&gone, "- ", ""),
                // After a change of page only the new one matters.
                n => format!("- {n} lines\n"),
            };
            text += &list(&new, "+ ", " Use see to read them.");
            if moved || text.is_empty() {
                text += "Some lines are in another order now. Use see to read them.\n";
            }
            text
        };
        if nothing && self.hidden && self.has("WebArea") {
            text += "The app is out of sight, where web pages do not animate. If this should have \
                     done something, open the app with shown and try again.\n";
        }
        if after.front && !self.front {
            text += "The app put itself in front of the others.\n";
        }
        if self.cut || after.cut {
            text += CUT;
        }
        text
    }
}

/// A title without the count of what is new in brackets, as in "(3) Family" or "Family [99+]".
fn uncounted(title: &str) -> &str {
    let count = |text: &str| {
        text.starts_with(char::is_numeric) && text.chars().all(|c| c.is_numeric() || c == '+')
    };
    let first = title.strip_prefix(['(', '[']);
    let first = first.and_then(|rest| rest.split_once([')', ']']));
    let last = title.strip_suffix([')', ']']);
    let last = last.and_then(|rest| rest.rsplit_once(['(', '[']));
    match (first, last) {
        (Some((new, name)), _) | (_, Some((name, new))) if count(new) => name,
        _ => title,
    }
}

/// Give each line that can be used its reference. It follows from where the
/// line stands and what it is called, and in a list, a table or a sheet from
/// what its entry says. Lookalikes also go by words that exist only once: those
/// of the closest part of the window that sets some of them apart, and those
/// before and after them in there. So when a list changes, an old reference does
/// not hit the entry that took the place.
///
/// Two words count, because the first can be a state that passes to another
/// entry. More would change too often. Numbers and what a field holds change
/// while an entry stays the same. They count only when they come first, as the
/// number of an order does, or when there are no words.
///
/// Where no word is right beside a lookalike, its number counts, from both sides
/// and with how many were not read. Then an old reference is of no use after one
/// of them came or went.
///
/// So an entry is taken for the old one if nothing but a later number tells
/// them apart. The first one of a flat list can be, too, if it has more texts
/// than the others.
fn refer(lines: &mut [Line], parts: &[Range<usize>]) {
    let mut alike = HashMap::<&str, Vec<usize>>::new();
    let mut said = HashMap::<(&str, &str), Vec<usize>>::new();
    for (at, line) in lines.iter().enumerate() {
        alike.entry(&line.place).or_default().push(at);
        for word in line.part.words() {
            said.entry((&line.place, word)).or_default().push(at);
        }
    }
    let once = said.into_iter().filter(|(_, at)| at.len() == 1);
    let mut once: Vec<_> = once.map(|((_, word), at)| (at[0], word)).collect();
    once.sort_unstable();
    // How much two stretches of lines look alike, from where they start.
    let fit = |a: &mut dyn Iterator<Item = usize>, b: &mut dyn Iterator<Item = usize>| {
        let same = |(a, b): &(usize, usize)| lines[*a].part.role == lines[*b].part.role;
        a.zip(b).take_while(same).count()
    };
    let mut known = vec![Value::Null; lines.len()];
    for (place, all) in alike.iter().filter(|(_, all)| all.len() > 1) {
        let names = |within: &Range<usize>, first: bool| {
            let start = once.partition_point(|o| o.0 < within.start);
            let here = once[start..].iter().take_while(|o| o.0 < within.end);
            let mut here = here.filter(|o| lines[o.0].place != **place);
            let lasts =
                |o: &&(usize, &str)| lines[o.0].part.name == o.1 && !o.1.contains(char::is_numeric);
            let mut names: Vec<_> = here.clone().filter(lasts).take(2).collect();
            if first {
                names.extend(here.next());
            } else if names.is_empty() {
                let word = here.clone().find(|o| o.1.contains(char::is_alphabetic));
                names.extend(word.or(here.next()));
            }
            // A word exists only once in its place, so the place is part of it.
            let placed = names.into_iter().map(|o| (lines[o.0].place.as_str(), o.1));
            placed.collect::<Vec<_>>()
        };
        let inside = |part: &Range<usize>| {
            let before = |line: usize| all.partition_point(|a| *a < line);
            &all[before(part.start)..before(part.end)]
        };
        let apart = |part: &&Range<usize>| (1..all.len()).contains(&inside(part).len());
        let around = parts.iter().filter(apart).map(|p| (names(p, true), p));
        let mut around: Vec<_> = around.filter(|(title, _)| !title.is_empty()).collect();
        around.sort_by_key(|(_, p)| (inside(p).len(), Reverse(p.len())));
        // The whole window sets nothing apart. It is for those that are left.
        let whole = 0..lines.len();
        around.push((vec![], &whole));
        for (title, part) in around {
            let spots = inside(part);
            if spots.iter().all(|at| !known[*at].is_null()) {
                continue;
            }
            // What stands between them, and at both ends as much as looks like that.
            let mut between: Vec<_> = spots.windows(2).map(|s| s[0] + 1..s[1]).collect();
            let (first, last) = (spots[0], spots[spots.len() - 1] + 1);
            let head = |b: &Range<usize>| fit(&mut (part.start..first).rev(), &mut b.clone().rev());
            let tail = |b: &Range<usize>| fit(&mut (last..part.end), &mut b.clone());
            let head = between.iter().map(head).max().unwrap_or(0);
            let tail = between.iter().map(tail).max().unwrap_or(0);
            between.insert(0, first - head..first);
            between.push(last..last + tail);
            let between: Vec<_> = between.iter().map(|b| names(b, false)).collect();
            // More of them can be among what was left out of the lists around them.
            let lists = lines[part.clone()].iter();
            let lists = lists.filter(|l| place.starts_with(&l.place));
            let left: usize = lists.map(|l| l.part.more).sum();
            let end = vec![];
            for (nth, &at) in spots.iter().enumerate() {
                if known[at].is_null() {
                    let named = |(_, names): &(usize, &Vec<_>)| !names.is_empty();
                    let mut before = between[..=nth].iter().rev().enumerate();
                    let before = before.find(named).unwrap_or((nth + 1, &end));
                    let mut after = between[nth + 1..].iter().enumerate();
                    let after = after.find(named).unwrap_or((spots.len() - nth, &end));
                    let left = (before.0 + after.0 > 0).then_some(left);
                    let own: Vec<_> = lines[at].part.words().collect();
                    known[at] = json!([own, title, before, after, left]);
                }
            }
        }
    }
    for (line, known) in lines.iter_mut().zip(known) {
        if line.part.usable() {
            line.reference = reference(&format!("{}{known}", line.place));
            line.text = format!("{} {}", line.text, line.reference);
        }
    }
}

/// One line for each, but no more than an answer holds.
pub fn list(lines: &[&str], mark: &str, hint: &str) -> String {
    let mut text = String::new();
    for (i, line) in lines.iter().enumerate() {
        if i == LINES || text.len() + mark.len() + line.len() + 1 > LETTERS {
            return text + &format!("{} more lines.{hint}\n", lines.len() - i);
        }
        text += &format!("{mark}{line}\n");
    }
    text
}
