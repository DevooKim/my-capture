//! The app from the shortcut to the clipboard, on a picture of a screen and in
//! windows off every display (see `src/probe.rs`).

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const SCRIPT: &str = r#"
# One click on a paragraph takes it.
take image
until overlay=[Image
on overlay
move 700 300
until hot=Some(("문단"
click 700 300
until clipboard=png 1296x82

# A drag that ends beyond the edge of the display.
take image
until overlay=[Image
press 1200 700
drag 1300 800
drag 1500 960
release 1500 960
until "Image:영역 240 × 200"

# Two blocks with ⇧, taken when it is let go.
take image
until overlay=[Image
move 700 300
until hot=Some(("문단"
hold shift
click 700 300 shift
click 700 240 shift
hold
until captures=3

# A notch of the wheel is one step, however small. Esc takes nothing.
take image
until overlay=[Image
move 700 300
until hot=Some(("문단"
wheel 700 300 -8
until hot=Some(("창"
wheel 700 300 -8
until hot=Some(("화면"
wheel 700 300 8
until hot=Some(("창"
key escape
until overlay=[]

# E opens the editor; what is drawn there can be undone and is copied.
take image
until overlay=[Image
move 700 300
until hot=Some(("문단"
key e
until editor=[Pick
on editor
key r
press 400 285
drag 450 290
drag 520 305
release 520 305
until shapes=["Rect(
key cmd-z
until shapes=[]
key shift-cmd-z
until shapes=["Rect(

# The next one stays selected: its width follows the slider, in one step to undo.
press 600 300
drag 610 303
drag 700 320
release 700 320
until 100x21 *3)"]
press 512 83
drag 560 83
drag 900 83
release 900 83
until 100x21 *20)"]
key cmd-z
until 100x21 *3)"]

# Its corners and its inside, one step each; the next one starts with them.
key v
click 600 310
until grips=["600,300"
click 629 83
click 742 83
until square: true, fill: Full
until undo=4
key cmd-z
until grips=[]
until square: true, fill: Full

# The wheel and a pinch zoom, the right button moves the picture.
wheel 470 300 100
until zoom=1.28
pinch 470 300 1
until zoom=2.57 at=(-362,268)
rpress 470 300
rdrag 400 300
rrelease 400 300
until undo=3 zoom=2.57 at=(-432,268)
key cmd-0
until zoom=1.00 at=(146,288)

# Space is the hand: for good, or as long as it is held. It moves a picture
# that fits as well, and leaves alone what is on it.
key space
until editor=[Hand
press 420 295
drag 440 305
drag 520 355
release 520 355
until undo=3 zoom=1.00 at=(246,348)
key r
until editor=[Draw(Rect)
down space
until editor=[Hand
press 520 355
drag 500 345
drag 420 295
release 420 295
until undo=3 zoom=1.00 at=(146,288)
up space
until editor=[Draw(Rect)
down space
still space
up space
until editor=[Draw(Rect)

# A blur has its own strength.
key b
press 500 292
drag 520 300
drag 560 310
release 560 310
until 60x19 *8)"]

# A color puts a line around a spotlight.
key s
press 180 292
drag 200 300
drag 240 310
release 240 310
until line: false
click 288 83
until line: true

# A text is a bubble whose tail can be put anywhere, and is written again with
# two clicks.
key t
click 459 83
click 300 300
type 확인
key enter
until label: Bubble
until grips=["300,300", "346,300", "318,330"]
press 318 330
drag 330 340
drag 400 318
release 400 318
until "400,318"]
double 322 300
type 함
key enter
until Text(확인함)
until "400,318"]
click 703 83
until label: Nothing

# A click puts a number, a drag also the arrow that comes out of it.
key n
click 560 300
until "Number(1)"] grips=[]
press 600 300
drag 620 300
drag 700 310
release 700 310
until "Number(2)"] grips=["700,310"]
click 651 83
until arrow: false
click 685 83
until grips=["700,310"]

# Esc lets go of what is picked, takes back what is going on, and with neither
# closes the window.
key escape
until grips=[]
key b
press 460 292
drag 440 295
drag 420 299
key escape
release 420 299
until undo=14
key escape
until editor=[]

# The text of a part: whatever tool was in use, an area can be picked at once.
do edit
until lines=2
key r
key g
until editor=[Pick
press 30 270
drag 60 290
drag 180 340
release 180 340
until area=Some((
click 304 362
until clipboard=text "이미지 객체는 메모리에 남아 빈칸이 그대로
until editor=[Pick

# ⌘W closes it too, and all of it is still there.
do edit
until Text(확인함)
key cmd-w
until editor=[]

# Copying ends the edit: a text still being written counts, the window closes.
do edit
until editor=[Pick
double 322 300
click 634 83
key enter
until label: Bubble
until "400,318"]
key t
click 400 300
type 끝
key cmd-c
until editor=[]
until clipboard=png 1296x82

# ⌘W closes every other window with a title bar as well.
do settings
until windows=1
on settings
key cmd-w
until windows=0
do library
until windows=1
on library
key cmd-w
until windows=0
do start
until windows=1
on start
key cmd-w
until windows=0
state
"#;

#[test]
fn from_the_shortcut_to_the_clipboard() {
    let dir = std::env::temp_dir().join(format!("my-capture-flow-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("script.txt");
    std::fs::write(&script, SCRIPT).unwrap();
    let mut app = Command::new(env!("CARGO_BIN_EXE_my-capture"))
        .env("MC_DIR", dir.join("data"))
        .env("MC_PROBE", &script)
        .env("MC_PROBE_SCREEN", Path::new("tests/desk.png"))
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let end = Instant::now() + Duration::from_secs(90);
    while app.try_wait().unwrap().is_none() {
        if Instant::now() > end {
            app.kill().unwrap();
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let said = String::from_utf8_lossy(&app.wait_with_output().unwrap().stderr).into_owned();
    let saved = std::fs::read_dir(dir.join("data/captures")).map_or(0, |d| d.count());
    let _ = std::fs::remove_dir_all(&dir);
    assert!(said.contains("[probe] done"), "{said}");
    assert!(!said.contains("[probe] n"), "{said}");
    assert_eq!(saved, 4, "{said}");
}
