//! A desk kept in one JSON file, so a test can talk without a real app.
use super::{Act, Desk, Look, Part, Read};
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize)]
struct State {
    #[serde(default = "chat_id")]
    id: String,
    #[serde(default)]
    running: bool,
    #[serde(default = "ready")]
    reply: String,
    /// The chat that is open.
    #[serde(default = "title")]
    title: String,
    #[serde(default)]
    texts: Vec<String>,
    #[serde(default)]
    field: String,
    #[serde(default)]
    log: Vec<String>,
    #[serde(default)]
    seen: Vec<PartKey>,
}

#[derive(Clone, Serialize, Deserialize)]
struct PartKey {
    name: String,
    takes_text: bool,
}

fn chat_id() -> String {
    "org.example.chat".into()
}

fn ready() -> String {
    "On it.".into()
}

fn title() -> String {
    "Chat".into()
}

pub struct FileDesk {
    path: PathBuf,
    state: State,
}

impl FileDesk {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        let state = match path.try_exists()? {
            true => serde_json::from_slice(&fs::read(&path)?)?,
            false => State {
                id: chat_id(),
                running: false,
                reply: ready(),
                title: title(),
                texts: vec!["Ready.".into()],
                field: String::new(),
                log: vec![],
                seen: vec![],
            },
        };
        let mut desk = Self { path, state };
        desk.save()?;
        Ok(desk)
    }

    fn save(&mut self) -> Result<()> {
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(&self.path, serde_json::to_vec_pretty(&self.state)?)?;
        Ok(())
    }

    fn window(&self) -> Part {
        let mut kids = vec![
            Part {
                role: "TextField".into(),
                name: "Message".into(),
                value: Some(self.state.field.clone()),
                does: vec!["Confirm".into()],
                ..Part::default()
            },
            Part {
                role: "Button".into(),
                name: "Send".into(),
                does: vec!["Press".into()],
                ..Part::default()
            },
        ];
        for text in &self.state.texts {
            kids.push(Part {
                role: "StaticText".into(),
                value: Some(text.clone()),
                ..Part::default()
            });
        }
        Part {
            role: "Window".into(),
            name: self.state.title.clone(),
            window: 1,
            does: vec!["Raise".into()],
            kids,
            ..Part::default()
        }
    }
}

impl Desk for FileDesk {
    fn id(&self, _: &Path) -> Result<String> {
        Ok(self.state.id.clone())
    }
    fn attach(&mut self, _: &Path, _: bool) -> Result<bool> {
        Ok(self.state.running)
    }
    fn look(&mut self, _: Read) -> Result<Look> {
        let mut window = self.window();
        let mut seen = Vec::new();
        fn walk(part: &mut Part, seen: &mut Vec<PartKey>) {
            part.at = seen.len();
            seen.push(PartKey {
                name: part.name.clone(),
                takes_text: part.takes_text(),
            });
            part.kids.iter_mut().for_each(|kid| walk(kid, seen));
        }
        walk(&mut window, &mut seen);
        self.state.seen = seen;
        self.save()?;
        Ok(Look {
            windows: if self.state.running {
                vec![window]
            } else {
                vec![]
            },
            menus: vec![],
            front: false,
            hidden: false,
            cut: false,
            quit: !self.state.running,
        })
    }
    fn act(&mut self, at: usize, act: &Act) -> Result<()> {
        let used = self
            .state
            .seen
            .get(at)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("nothing at {at}"))?;
        self.state.log.push(match act {
            Act::Do(action) => format!("{action} {}", used.name),
            Act::Select => format!("Select {}", used.name),
            Act::Text(text) => format!("Text {}: {text}", used.name),
            Act::Number(number) => format!("Number {}: {number}", used.name),
        });
        match act {
            Act::Text(text) => self.state.field = (*text).into(),
            Act::Do("Press") if used.name == "Send" || used.takes_text => {
                let said = std::mem::take(&mut self.state.field);
                if !said.is_empty() {
                    self.state.texts.push(said);
                }
                self.state.texts.push(self.state.reply.clone());
            }
            _ => {}
        }
        self.save()
    }
    fn idle(&self) -> f64 {
        999.0
    }
    fn start(&mut self, _: &Path, _: bool, shown: bool) -> Result<()> {
        self.state.running = true;
        self.state.log.push(if shown {
            "Start shown".into()
        } else {
            "Start hidden".into()
        });
        if self.state.texts.is_empty() {
            self.state.texts.push("Ready.".into());
        }
        self.save()
    }
    fn quit(&mut self) -> Result<()> {
        self.state.running = false;
        self.save()
    }
    fn leash(&self) -> Result<()> {
        Ok(())
    }
    fn picture(&self, _: u32, _: &Path) -> Result<()> {
        bail!("no picture")
    }
}
