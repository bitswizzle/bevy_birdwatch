//! The `birdwatch` command line driving the sunlit binary it starts, which serves itself
//! because `birdwatch start` started it.

#[path = "../../meadow/tests/common/cli.rs"]
mod cli;

use birdwatch_cli::OK;
use cli::{birdwatch, sessions};

/// Pins #76 on a served game: `shot` of a 3D scene whose sun casts shadows succeeds early,
/// while pipelines compile, and once they have compiled it saves the shadow. The game
/// keeps serving afterwards. The crash took the game down with the first shot.
#[test]
fn the_command_line_shoots_a_game_with_shadows() {
    let sessions = sessions("shadows");
    let (code, out) = birdwatch(&sessions, &["start", "--", env!("CARGO_BIN_EXE_sunlit")]);
    assert_eq!(code, OK, "{out}");
    birdwatch(&sessions, &["step", "2"]);
    let (code, out) = birdwatch(&sessions, &["shot", "early"]);
    assert_eq!(code, OK, "{out}");
    // The scene's 3D pipelines took about 90 driven steps to compile.
    birdwatch(&sessions, &["step", "120"]);
    let (code, out) = birdwatch(&sessions, &["shot", "sunlit"]);
    assert_eq!(code, OK, "{out}");

    // Where the camera sees `sunlit::IN_SHADOW` and `IN_SUN`, as `tests/shadow.rs` projects them.
    let shot = image::open(sessions.join("default").join("sunlit.png")).unwrap().to_rgba8();
    let brightness = |x, y| shot.get_pixel(x, y).0[..3].iter().map(|&c| u32::from(c)).sum::<u32>();
    let (shade, sun) = (brightness(478, 359), brightness(801, 359));
    assert!(shade * 2 < sun, "no shadow on the lawn: {shade} in shadow, {sun} in sun");

    let (code, out) = birdwatch(&sessions, &["step", "1"]);
    assert_eq!((code, out.lines().next()), (OK, Some("frame 123")), "{out}");
    assert_eq!(birdwatch(&sessions, &["stop"]).0, OK);
}
