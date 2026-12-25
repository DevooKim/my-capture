//! Shortcuts: what each one does, how it is shown, and which ones clash.
//! A shortcut is written as `alt-1` or `shift-cmd-s`: GPUI's name of the key,
//! the modifiers always in the order ctrl, alt, shift, cmd.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Act {
    Image,
    Text,
    Record,
    Scroll,
    Color,
    Again,
    Library,
    Wider,
    Narrower,
    ToEditor,
    ToPin,
    ToFile,
    Timer,
    Pick,
    Hand,
    Rect,
    Oval,
    Arrow,
    Pen,
    Type,
    Number,
    Mark,
    Spot,
    Blur,
    Rule,
    Drop,
    Backdrop,
    Read,
}

/// Where a shortcut works.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Anywhere,
    Taking,
    Editor,
}

impl Scope {
    pub const ALL: [Scope; 3] = [Scope::Anywhere, Scope::Taking, Scope::Editor];

    pub fn label(self) -> &'static str {
        match self {
            Scope::Anywhere => "전역 단축키",
            Scope::Taking => "캡처할 때",
            Scope::Editor => "편집 창",
        }
    }
}

pub struct Entry {
    pub scope: Scope,
    pub act: Act,
    pub label: &'static str,
    pub key: &'static str,
}

const fn entry(scope: Scope, act: Act, label: &'static str, key: &'static str) -> Entry {
    Entry {
        scope,
        act,
        label,
        key,
    }
}

/// Every shortcut with its default, in the order the settings show them.
pub const ENTRIES: [Entry; 28] = [
    entry(Scope::Anywhere, Act::Image, "이미지 캡처", "alt-1"),
    entry(Scope::Anywhere, Act::Text, "텍스트 캡처", "alt-2"),
    entry(Scope::Anywhere, Act::Record, "화면 녹화", "alt-3"),
    entry(Scope::Anywhere, Act::Scroll, "스크롤 캡처", "alt-4"),
    entry(Scope::Anywhere, Act::Color, "색상 코드 복사", "alt-5"),
    entry(Scope::Anywhere, Act::Again, "이전 영역 다시 캡처", "alt-0"),
    entry(Scope::Anywhere, Act::Library, "보관함 열기", ""),
    entry(Scope::Taking, Act::Wider, "선택 범위 넓히기", "up"),
    entry(Scope::Taking, Act::Narrower, "선택 범위 좁히기", "down"),
    entry(Scope::Taking, Act::ToEditor, "편집 창에서 열기", "e"),
    entry(Scope::Taking, Act::ToPin, "화면에 고정", "p"),
    entry(Scope::Taking, Act::ToFile, "파일로 저장", "cmd-s"),
    entry(Scope::Taking, Act::Timer, "타이머", "t"),
    entry(Scope::Editor, Act::Pick, "선택 및 자르기", "v"),
    entry(Scope::Editor, Act::Hand, "이미지 이동", "space"),
    entry(Scope::Editor, Act::Rect, "사각형", "r"),
    entry(Scope::Editor, Act::Oval, "타원", "o"),
    entry(Scope::Editor, Act::Arrow, "화살표", "a"),
    entry(Scope::Editor, Act::Pen, "펜", "d"),
    entry(Scope::Editor, Act::Type, "텍스트", "t"),
    entry(Scope::Editor, Act::Number, "번호", "n"),
    entry(Scope::Editor, Act::Mark, "형광펜", "h"),
    entry(Scope::Editor, Act::Spot, "스포트라이트", "s"),
    entry(Scope::Editor, Act::Blur, "블러", "b"),
    entry(Scope::Editor, Act::Rule, "거리 측정", "l"),
    entry(Scope::Editor, Act::Drop, "색상 추출", "i"),
    entry(Scope::Editor, Act::Backdrop, "배경", "k"),
    entry(Scope::Editor, Act::Read, "텍스트 인식", "g"),
];

/// Keys the app uses itself and macOS shortcuts nobody should lose.
const TAKEN: [&str; 24] = [
    "escape",
    "enter",
    "space",
    "tab",
    "left",
    "right",
    "cmd-c",
    "cmd-v",
    "cmd-x",
    "cmd-a",
    "cmd-z",
    "shift-cmd-z",
    "cmd-w",
    "cmd-q",
    "cmd-h",
    "cmd-m",
    "cmd-tab",
    "cmd-space",
    "shift-cmd-3",
    "shift-cmd-4",
    "shift-cmd-5",
    "cmd-0",
    "cmd-=",
    "cmd--",
];

fn info(act: Act) -> &'static Entry {
    ENTRIES
        .iter()
        .find(|e| e.act == act)
        .expect("every act has an entry")
}

/// The shortcuts in use. Only the changed ones are written to disk.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Keys(BTreeMap<Act, String>);

impl Keys {
    /// Empty when there is none.
    pub fn get(&self, act: Act) -> &str {
        self.0
            .get(&act)
            .map(String::as_str)
            .unwrap_or(info(act).key)
    }

    pub fn find(&self, scope: Scope, pressed: &str) -> Option<Act> {
        ENTRIES
            .iter()
            .find(|e| e.scope == scope && !pressed.is_empty() && self.get(e.act) == pressed)
            .map(|e| e.act)
    }

    /// Gives `act` another shortcut (or none), or says why not.
    pub fn set(&mut self, act: Act, key: &str) -> Result<(), String> {
        let me = info(act);
        if !key.is_empty() {
            if TAKEN.contains(&key) && key != me.key {
                return Err(format!("{} · 다른 기능에 쓰이는 키입니다", show(key)));
            }
            let (held, name) = split(key);
            // Without one of these the key could not be typed anywhere any more.
            let free = held.split('-').any(|h| ["ctrl", "alt", "cmd"].contains(&h));
            let function = name.len() > 1 && name.starts_with('f');
            if me.scope == Scope::Anywhere && !free && !function {
                return Err("⌘, ⌥, ⌃ 중 하나를 함께 눌러야 합니다".into());
            }
            if me.scope == Scope::Taking && ["1", "2", "3", "4", "5"].contains(&key) {
                return Err(format!("{key} · 캡처 종류를 전환하는 키입니다"));
            }
            let clash = ENTRIES.iter().find(|e| {
                e.act != act
                    && self.get(e.act) == key
                    && (e.scope == me.scope
                        || e.scope == Scope::Anywhere
                        || me.scope == Scope::Anywhere)
            });
            if let Some(other) = clash {
                return Err(format!(
                    "{} · 이미 ‘{}’에 사용 중입니다",
                    show(key),
                    other.label
                ));
            }
        }
        if key == me.key {
            self.0.remove(&act);
        } else {
            self.0.insert(act, key.to_string());
        }
        Ok(())
    }

    pub fn reset(&mut self) {
        self.0.clear();
    }

    pub fn is_default(&self) -> bool {
        self.0.is_empty()
    }
}

/// `1` for `!`: the key without shift, on a US or Korean keyboard.
pub fn unshifted(key: &str) -> Option<&'static str> {
    const UP: &str = "!@#$%^&*()_+{}|:\"<>?~";
    const DOWN: &str = "1234567890-=[]\\;',./`";
    let i = UP.find(key).filter(|_| key.len() == 1)?;
    DOWN.get(i..=i)
}

/// The modifiers and the key itself, which may be a hyphen: `cmd--`.
fn split(key: &str) -> (&str, &str) {
    key.split_at(match key.strip_suffix("--") {
        Some(_) => key.len() - 1,
        None => key.rfind('-').filter(|i| *i > 0).map_or(0, |i| i + 1),
    })
}

/// `alt-shift-1` as `⌥⇧1`.
pub fn show(key: &str) -> String {
    let (held, name) = split(key);
    let mut out = String::new();
    for (word, sign) in [("ctrl", '⌃'), ("alt", '⌥'), ("shift", '⇧'), ("cmd", '⌘')] {
        if held.split('-').any(|h| h == word) {
            out.push(sign);
        }
    }
    out.push_str(match name {
        "up" => "↑",
        "down" => "↓",
        "left" => "←",
        "right" => "→",
        "enter" => "⏎",
        "escape" => "Esc",
        "tab" => "⇥",
        "space" => "Space",
        "backspace" => "⌫",
        "delete" => "⌦",
        _ => return out + &name.to_uppercase(),
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_do_not_clash() {
        for e in &ENTRIES {
            let mut keys = Keys::default();
            // Setting a default again runs every check against the others.
            keys.set(e.act, e.key)
                .unwrap_or_else(|why| panic!("{}: {why}", e.label));
            assert!(keys.is_default());
        }
    }

    #[test]
    fn finds_the_key_under_a_sign() {
        assert_eq!(unshifted("!"), Some("1"));
        assert_eq!(unshifted("_"), Some("-"));
        assert_eq!(unshifted("~"), Some("`"));
        assert_eq!(unshifted("1"), None);
        assert_eq!(unshifted(""), None);
        assert_eq!(unshifted("space"), None);
    }

    #[test]
    fn refuses_clashes_and_says_why() {
        let mut keys = Keys::default();
        assert!(keys.set(Act::Oval, "r").unwrap_err().contains("사각형"));
        assert!(keys.set(Act::Oval, "alt-1").unwrap_err().contains("이미지"));
        assert!(keys.set(Act::Image, "r").unwrap_err().contains("⌘"));
        assert!(keys.set(Act::Image, "shift-r").is_err());
        assert!(Keys::default().set(Act::Image, "shift-cmd-r").is_ok());
        assert!(keys.set(Act::Image, "shift-cmd-4").is_err());
        assert!(keys.set(Act::Timer, "3").is_err());
        assert!(keys.is_default(), "a refused key changes nothing");
        // The same key is fine where the two never listen together.
        assert_eq!(keys.get(Act::Timer), keys.get(Act::Type));
        keys.set(Act::Image, "f5").unwrap();
        keys.set(Act::Oval, "").unwrap();
        keys.set(Act::Rect, "o").unwrap();
        assert_eq!(keys.find(Scope::Editor, "o"), Some(Act::Rect));
        assert_eq!(keys.find(Scope::Anywhere, "f5"), Some(Act::Image));
        assert_eq!(keys.find(Scope::Editor, ""), None);
        let saved = serde_json::to_string(&keys).unwrap();
        assert_eq!(serde_json::from_str::<Keys>(&saved).unwrap(), keys);
        keys.reset();
        assert!(keys.is_default());
    }

    #[test]
    fn shows_mac_symbols() {
        assert_eq!(show("alt-1"), "⌥1");
        assert_eq!(show("ctrl-alt-shift-cmd-s"), "⌃⌥⇧⌘S");
        assert_eq!(show("cmd--"), "⌘-");
        assert_eq!(show("-"), "-");
        assert_eq!(show("up"), "↑");
        assert_eq!(show(""), "");
    }
}
