//! Captures on disk: a folder each, holding the untouched picture (or movie),
//! a thumbnail, and `item.json` with everything done to it.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::blocks::Block;
use crate::color::Format;
use crate::doc::Doc;
use crate::geom::Rect;
use crate::settings::{write_whole, Movie};
use crate::text::{prose, within, Line};
use crate::time::now_ms;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Image,
    Text,
    Record,
    Color,
}

/// How a recording is saved. The movie itself keeps its full length.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Cut {
    pub secs: f64,
    pub a: f64,
    pub b: f64,
    pub fps: u32,
    pub scale: f32,
    pub format: Movie,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    pub kind: Kind,
    /// What was picked: 문단, 창, 영역.
    pub name: String,
    pub at: i64,
    /// Where it was, in the coordinates of `Display::r`. A pin goes back there.
    pub place: Rect,
    /// Pixels per point.
    pub k: f32,
    /// Corner radius of a captured window.
    pub radius: f32,
    pub doc: Doc,
    /// Blocks and text of the picture, in points from its top left.
    pub blocks: Vec<Block>,
    pub lines: Vec<Line>,
    /// The picture was looked through for text; without it `lines` says nothing.
    #[serde(default)]
    pub read: bool,
    pub color: u32,
    pub cut: Option<Cut>,
    #[serde(skip)]
    search: String,
}

impl Item {
    pub fn new(id: String, kind: Kind, name: &str, place: Rect, k: f32) -> Item {
        Item {
            id,
            kind,
            name: name.into(),
            at: now_ms(),
            place,
            k,
            radius: 0.,
            doc: Doc::new(place.w, place.h),
            blocks: Vec::new(),
            lines: Vec::new(),
            read: false,
            color: 0,
            cut: None,
            search: String::new(),
        }
    }

    /// The text that can be seen: inside the crop and not hidden.
    pub fn text(&self) -> Vec<Line> {
        within(&self.lines, self.doc.crop, &self.doc.hidden())
    }

    pub fn title(&self, color: Format) -> String {
        match self.kind {
            Kind::Image => format!(
                "{} {} × {}",
                self.name,
                self.doc.crop.w.round(),
                self.doc.crop.h.round()
            ),
            Kind::Text => prose(&self.text(), true),
            Kind::Color => color.write(self.color),
            Kind::Record => self.cut.map_or(String::new(), |c| {
                let format = match c.format {
                    Movie::Gif => "GIF",
                    Movie::Mp4 => "MP4",
                };
                format!("{format} {:.1}초", c.b - c.a)
            }),
        }
    }

    fn index(&mut self) {
        self.search = match self.kind {
            Kind::Color => Format::ALL.map(|f| f.write(self.color)).join(" "),
            _ => format!("{} {}", self.name, prose(&self.text(), true)),
        }
        .to_lowercase();
    }
}

pub struct Library {
    dir: PathBuf,
    /// Newest first.
    items: Vec<Item>,
}

impl Library {
    /// Reads every capture. One that cannot be read is left alone on disk.
    pub fn open(dir: &Path) -> Library {
        let mut items = Vec::new();
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path().join("item.json");
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            match serde_json::from_str::<Item>(&text) {
                Ok(mut item) => {
                    // The folder is the name everything else goes by.
                    item.id = entry.file_name().to_string_lossy().into_owned();
                    item.index();
                    items.push(item);
                }
                Err(err) => eprintln!("[capture] {}: {err}", path.display()),
            }
        }
        items.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| b.id.cmp(&a.id)));
        Library {
            dir: dir.into(),
            items,
        }
    }

    /// A folder for a new capture.
    pub fn reserve(&self) -> Result<String, String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let mut n = now_ms();
        loop {
            match std::fs::create_dir(self.dir.join(n.to_string())) {
                Ok(()) => return Ok(n.to_string()),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
                Err(e) => return Err(format!("{}: {e}", self.dir.display())),
            }
        }
    }

    pub fn picture(&self, id: &str) -> PathBuf {
        self.dir.join(id).join("picture.png")
    }

    pub fn thumb(&self, id: &str) -> PathBuf {
        self.dir.join(id).join("thumb.png")
    }

    pub fn movie(&self, id: &str) -> PathBuf {
        self.dir.join(id).join("movie.mp4")
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn get(&self, id: &str) -> Option<&Item> {
        self.items.iter().find(|i| i.id == id)
    }

    fn write(&self, item: &Item) -> Result<(), String> {
        let text = serde_json::to_string(item).map_err(|e| e.to_string())?;
        write_whole(&self.dir.join(&item.id).join("item.json"), text.as_bytes())
    }

    pub fn add(&mut self, mut item: Item) -> Result<(), String> {
        item.index();
        let written = self.write(&item);
        // Kept for this run even when the disk is full.
        self.items.insert(0, item);
        written
    }

    /// Changes a capture in memory and on disk; nothing when it is gone.
    pub fn update(&mut self, id: &str, change: impl FnOnce(&mut Item)) -> Result<(), String> {
        let Some(i) = self.items.iter().position(|i| i.id == id) else {
            return Ok(());
        };
        change(&mut self.items[i]);
        self.items[i].index();
        self.write(&self.items[i])
    }

    pub fn remove(&mut self, id: &str) -> Result<(), String> {
        self.items.retain(|i| i.id != id);
        std::fs::remove_dir_all(self.dir.join(id)).map_err(|e| e.to_string())
    }

    /// Places in `items` of the captures of a kind whose text or name has
    /// `query` in it.
    pub fn find(&self, kind: Option<Kind>, query: &str) -> Vec<usize> {
        let query = query.trim().to_lowercase();
        let hit = |i: &Item| kind.is_none_or(|k| i.kind == k) && i.search.contains(&query);
        (0..self.items.len())
            .filter(|i| hit(&self.items[*i]))
            .collect()
    }
}

/// Blocks of the screen as blocks of a capture of `area`: cut to it, moved to
/// its corner, without what is left too small to click. A capture of one
/// window has only that window's, and they lie on the picture itself.
pub fn local_blocks(blocks: &[Block], area: Rect, window: Option<u32>) -> Vec<Block> {
    let own = window.and_then(|id| blocks.iter().find(|b| b.window == Some(id)));
    blocks
        .iter()
        .filter(|b| b.z >= 0 && own.is_none_or(|w| b.z == w.z && b.window.is_none()))
        .map(|b| Block {
            r: b.r.intersect(area).shift(-area.x, -area.y),
            z: if own.is_some() { -1 } else { b.z },
            window: None,
            scrolls: false,
            ..b.clone()
        })
        .filter(|b| b.r.w > 5. && b.r.h > 5.)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocks::Kind as B;
    use crate::doc::{Form, Shape, Style, Tool};
    use crate::geom::{pt, rect};
    use crate::text::Word;

    fn line(s: &str, y: f32) -> Line {
        let r = rect(0., y, s.chars().count() as f32 * 10., 16.);
        Line {
            r,
            words: vec![Word { r, s: s.into() }],
            para: 0,
        }
    }

    #[test]
    fn keeps_captures_and_finds_them_by_their_text() {
        let dir = std::env::temp_dir().join(format!("mc-library-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut lib = Library::open(&dir);
        assert!(lib.items().is_empty());
        let mut ids = Vec::new();
        for (kind, text) in [(Kind::Image, "첫 표지"), (Kind::Text, "jian@example.com")] {
            let mut item = Item::new(
                lib.reserve().unwrap(),
                kind,
                "문단",
                rect(0., 0., 300., 80.),
                2.,
            );
            item.lines = vec![line(text, 10.)];
            ids.push(item.id.clone());
            lib.add(item).unwrap();
        }
        assert_ne!(ids[0], ids[1], "two captures in one millisecond");
        // Hidden under a blur, the text is neither shown nor found.
        assert_eq!(lib.find(None, "JIAN").len(), 1);
        lib.update(&ids[1], |i| {
            i.doc.shapes.push(Shape {
                tool: Tool::Blur,
                form: Form::Box(rect(0., 0., 300., 40.)),
                color: 0,
                size: 3.,
                style: Style::default(),
                tail: None,
                wide: None,
                seed: 1,
            })
        })
        .unwrap();
        assert_eq!(lib.find(None, "jian").len(), 0);

        let mut again = Library::open(&dir);
        assert_eq!(again.items(), lib.items());
        assert_eq!(again.items()[0].id, ids[1], "newest first");
        assert_eq!(again.find(Some(Kind::Image), "표지").len(), 1);
        assert_eq!(again.find(Some(Kind::Record), "").len(), 0);
        again.remove(&ids[0]).unwrap();
        assert!(!dir.join(&ids[0]).exists() && again.get(&ids[0]).is_none());
        again.update("gone", |_| panic!("not there")).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_window_capture_keeps_only_its_own_blocks() {
        let block = |kind, r, z, window| Block {
            kind,
            r,
            z,
            window,
            radius: 0.,
            scrolls: false,
        };
        let blocks = [
            block(B::Screen, rect(0., 0., 1000., 800.), -1, None),
            block(B::Window, rect(100., 100., 400., 300.), 1, Some(7)),
            block(B::Line, rect(120., 120., 50., 20.), 1, None),
            block(B::Window, rect(300., 200., 400., 300.), 2, Some(8)),
            block(B::Line, rect(320., 220., 50., 20.), 2, None),
        ];
        let own = local_blocks(&blocks, blocks[1].r, Some(7));
        assert_eq!(own.len(), 1);
        assert_eq!(own[0].r, rect(20., 20., 50., 20.));
        assert_eq!(
            crate::blocks::path(&own, pt(30., 30.)).len(),
            1,
            "it can be pointed at"
        );
        // An area takes from every window it shows.
        let area = local_blocks(&blocks, rect(140., 110., 240., 140.), None);
        assert_eq!(area.iter().filter(|b| b.kind == B::Line).count(), 2);
        assert!(area.iter().all(|b| b.window.is_none()));
    }
}
