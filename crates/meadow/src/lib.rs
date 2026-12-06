//! Meadow, a small game that exercises every part of the birdwatch driver.
//!
//! A menu with buttons, a player moved by the keyboard that collects seeds, birds you
//! spot by clicking them, a pond drawn by a shader of the game's own, and a HUD. Every position is fixed, so a driven run is the
//! same on every machine.

// Bevy 0.20 deprecates the prelude's `Button`, now an alias that cannot be spawned as a
// value, for the headless widget in `ui_widgets` (bevyengine/bevy#25197). `DefaultPlugins`
// adds that widget's plugins.
use bevy::{
    app::PluginGroupBuilder,
    audio::Pitch,
    prelude::*,
    render::render_resource::AsBindGroup,
    shader::ShaderRef,
    sprite_render::{Material2d, Material2dPlugin},
    ui_widgets::{Button, TextInput},
};
use bevy_birdwatch::{AddProbe, TestId};

/// The game built on `plugins`: `DefaultPlugins.build()` for a window, or
/// `bevy_birdwatch::headless(DefaultPlugins.build(), default())` for a driven run.
pub fn app(plugins: PluginGroupBuilder) -> App {
    let mut app = App::new();
    app.add_plugins((plugins, MeadowPlugin));
    app
}

/// Which screen the game shows.
#[derive(States, Default, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Screen {
    /// The title and its buttons.
    #[default]
    Menu,
    /// A round in the meadow.
    Playing,
    /// A journal of birds, with panels and a feather to drop in a basket.
    Journal,
}

/// What the journal screen recorded.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Journal {
    /// Clicks on the left panel's OK button.
    pub left_oks: u32,
    /// Clicks on the right panel's OK button.
    pub right_oks: u32,
    /// Whether the feather was dropped on the basket.
    pub feather_in_basket: bool,
}

/// How many entries the journal's list holds, more than fit, so it scrolls.
pub const JOURNAL_ENTRIES: usize = 30;

/// Seeds collected and birds spotted in the current round.
#[derive(Resource, Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Score {
    /// Seeds the player has walked over.
    pub seeds: u32,
    /// Birds clicked at least once.
    pub birds: u32,
}

/// The sprite the keyboard moves.
#[derive(Component)]
pub struct Player;

/// A seed the player collects by touching it.
#[derive(Component)]
pub struct Seed;

/// A bird, spotted once clicked.
#[derive(Component, Default)]
pub struct Bird {
    /// Whether a click has spotted the bird this round.
    pub spotted: bool,
    /// Whether the pointer is over the bird now.
    pub hovered: bool,
}

#[derive(Component)]
struct HudText;

/// Player speed in world units per second.
pub const SPEED: f32 = 240.0;

/// Where each seed lies, in world units from the meadow's centre.
pub const SEEDS: [Vec2; 5] = [Vec2::new(120.0, 0.0), Vec2::new(240.0, 0.0), Vec2::new(0.0, 160.0), Vec2::new(-200.0, -120.0), Vec2::new(300.0, 200.0)];

/// Where the pond lies, in world units from the meadow's centre, and its size.
pub const POND: Rect = Rect { min: Vec2::new(-240.0, 10.0), max: Vec2::new(-120.0, 70.0) };

/// The pond's colour, in sRGB, as its shader draws it.
pub const POND_COLOR: Color = Color::srgb(0.2, 0.7, 0.75);

/// The pond's look: a colour its own shader file, `assets/shaders/pond.wesl`, paints.
#[derive(Asset, TypePath, AsBindGroup, Clone)]
pub struct PondMaterial {
    /// The colour the pond shows.
    #[uniform(0)]
    pub color: LinearRgba,
}

impl Material2d for PondMaterial {
    fn fragment_shader() -> ShaderRef {
        "shaders/pond.wesl".into()
    }
}

/// Each bird's name and position, in world units from the meadow's centre.
pub const BIRDS: [(&str, Vec2); 3] = [("Robin", Vec2::new(-300.0, 180.0)), ("Wren", Vec2::new(-80.0, -220.0)), ("Finch", Vec2::new(360.0, -160.0))];

/// The whole game, on top of Bevy's default plugins.
pub struct MeadowPlugin;

impl Plugin for MeadowPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(Material2dPlugin::<PondMaterial>::default())
            .init_state::<Screen>()
            .init_resource::<Score>()
            .init_resource::<Journal>()
            .insert_resource(ClearColor(Color::srgb(0.12, 0.2, 0.12)))
            .add_systems(Startup, |mut commands: Commands| { commands.spawn(Camera2d); })
            .add_systems(OnEnter(Screen::Menu), spawn_menu)
            .add_systems(OnEnter(Screen::Playing), spawn_meadow)
            .add_systems(OnEnter(Screen::Journal), spawn_journal)
            .add_systems(Update, (move_player, collect_seeds, update_hud, back_to_menu).run_if(in_state(Screen::Playing)))
            // For driven runs, so reports show what the game was doing frame by frame.
            .add_probe("screen", |world| world.get_resource::<State<Screen>>().map_or_else(String::new, |s| format!("{:?}", s.get())))
            .add_probe("score", |world| world.get_resource::<Score>().map_or_else(String::new, |s| format!("{} seeds, {} birds", s.seeds, s.birds)))
            // Whole nanoseconds, so a client checks the frame time it set exactly.
            .add_probe("elapsed_ns", |world| world.get_resource::<Time<Virtual>>().map_or_else(String::new, |time| time.elapsed().as_nanos().to_string()));
    }
}

fn button(label: &str) -> impl Bundle {
    (
        Button,
        TestId::new(label.to_lowercase()),
        Node { width: px(220), height: px(56), justify_content: JustifyContent::Center, align_items: AlignItems::Center, ..default() },
        BackgroundColor(Color::srgb(0.25, 0.35, 0.25)),
        children![(Text::new(label), TextFont { font_size: FontSize::Px(28.0), ..default() })],
    )
}

fn spawn_menu(mut commands: Commands) {
    commands
        .spawn((
            DespawnOnExit(Screen::Menu),
            Node { width: percent(100), height: percent(100), flex_direction: FlexDirection::Column, justify_content: JustifyContent::Center, align_items: AlignItems::Center, row_gap: px(16), ..default() },
        ))
        .with_children(|root| {
            root.spawn((Text::new("MEADOW"), TextFont { font_size: FontSize::Px(64.0), ..default() }));
            // A short tone marks the start of a round, which recordings carry (#37).
            root.spawn(button("PLAY")).observe(|_: On<PointerClick>, mut commands: Commands, mut pitches: ResMut<Assets<Pitch>>, mut next: ResMut<NextState<Screen>>, mut score: ResMut<Score>| {
                *score = Score::default();
                next.set(Screen::Playing);
                commands.spawn((AudioPlayer(pitches.add(Pitch::new(440.0, std::time::Duration::from_millis(500)))), PlaybackSettings::DESPAWN));
            });
            root.spawn(button("JOURNAL")).observe(|_: On<PointerClick>, mut next: ResMut<NextState<Screen>>| next.set(Screen::Journal));
            root.spawn(button("QUIT")).observe(|_: On<PointerClick>, mut exit: MessageWriter<AppExit>| { exit.write(AppExit::Success); });
        });
}

fn spawn_meadow(mut commands: Commands, mut meshes: ResMut<Assets<Mesh>>, mut ponds: ResMut<Assets<PondMaterial>>) {
    commands.spawn((
        DespawnOnExit(Screen::Playing),
        Name::new("Pond"),
        Mesh2d(meshes.add(Rectangle::from_size(POND.size()))),
        MeshMaterial2d(ponds.add(PondMaterial { color: POND_COLOR.into() })),
        Transform::from_translation(POND.center().extend(-1.0)),
    ));
    commands.spawn((DespawnOnExit(Screen::Playing), Player, Name::new("Player"), Sprite::from_color(Color::srgb(0.9, 0.5, 0.2), Vec2::splat(32.0)), Transform::default()));
    for at in SEEDS {
        commands.spawn((DespawnOnExit(Screen::Playing), Seed, Sprite::from_color(Color::srgb(0.95, 0.9, 0.3), Vec2::splat(12.0)), Transform::from_translation(at.extend(0.0))));
    }
    for (name, at) in BIRDS {
        // Sprite picking only hits sprites that carry `Pickable`.
        commands
            .spawn((DespawnOnExit(Screen::Playing), Bird::default(), Name::new(name), Pickable::default(), Sprite::from_color(Color::srgb(0.3, 0.5, 0.9), Vec2::splat(40.0)), Transform::from_translation(at.extend(1.0))))
            .observe(|click: On<PointerClick>, mut birds: Query<(&mut Bird, &mut Sprite)>, mut score: ResMut<Score>| {
                let Ok((mut bird, mut sprite)) = birds.get_mut(click.entity) else { return };
                if !bird.spotted {
                    bird.spotted = true;
                    sprite.color = Color::srgb(0.95, 0.3, 0.6);
                    score.birds += 1;
                }
            })
            .observe(|over: On<PointerOver>, mut birds: Query<&mut Bird>| {
                if let Ok(mut bird) = birds.get_mut(over.entity) { bird.hovered = true; }
            })
            .observe(|out: On<PointerOut>, mut birds: Query<&mut Bird>| {
                if let Ok(mut bird) = birds.get_mut(out.entity) { bird.hovered = false; }
            });
    }
    commands.spawn((DespawnOnExit(Screen::Playing), HudText, Text::new(""), Node { position_type: PositionType::Absolute, left: px(16), top: px(12), ..default() }));
}

fn panel(id: &'static str, left: bool) -> impl Bundle {
    (
        TestId::new(id),
        Node { width: px(260), height: px(140), flex_direction: FlexDirection::Column, align_items: AlignItems::Center, justify_content: JustifyContent::SpaceAround, ..default() },
        BackgroundColor(Color::srgb(0.18, 0.26, 0.18)),
        children![Text::new(if left { "Left page" } else { "Right page" })],
    )
}

/// How far the feather has been dragged from where the layout put it.
#[derive(Component, Default)]
struct Dragged(Vec2);

fn spawn_journal(mut commands: Commands, mut journal: ResMut<Journal>) {
    *journal = Journal::default();
    let root = commands
        .spawn((
            DespawnOnExit(Screen::Journal),
            Node { width: percent(100), height: percent(100), flex_direction: FlexDirection::Row, justify_content: JustifyContent::SpaceEvenly, align_items: AlignItems::Center, ..default() },
        ))
        .id();
    // A list taller than its box. Bevy's UI does not scroll on wheel input by itself, so
    // the list handles it, as a game would.
    let list = commands
        .spawn((
            TestId::new("journal-list"),
            Node { width: px(260), height: px(400), flex_direction: FlexDirection::Column, overflow: Overflow::scroll_y(), ..default() },
            ScrollPosition::default(),
            BackgroundColor(Color::srgb(0.15, 0.22, 0.15)),
            ChildOf(root),
        ))
        .observe(|scroll: On<PointerScroll>, mut lists: Query<&mut ScrollPosition>| {
            if let Ok(mut position) = lists.get_mut(scroll.entity) { position.y = (position.y - scroll.y).max(0.0); }
        })
        .id();
    for n in 1..=JOURNAL_ENTRIES {
        commands.spawn((Text::new(format!("Entry {n}")), Node { height: px(40), flex_shrink: 0.0, ..default() }, ChildOf(list)));
    }
    let pages = commands.spawn((Node { flex_direction: FlexDirection::Column, row_gap: px(24), ..default() }, ChildOf(root))).id();
    for (id, left) in [("left-panel", true), ("right-panel", false)] {
        let page = commands.spawn((panel(id, left), ChildOf(pages))).id();
        commands.spawn((button("OK"), ChildOf(page))).observe(move |_: On<PointerClick>, mut journal: ResMut<Journal>| {
            if left { journal.left_oks += 1 } else { journal.right_oks += 1 }
        });
    }
    // A name field, focused by a click, as Bevy's text input needs input focus to edit.
    // Since Bevy 0.20, `EditableText` holds only the text, and `TextInput` adds the
    // editing (bevyengine/bevy#24929).
    commands
        .spawn((
            TestId::new("journal-name"),
            TextInput,
            bevy::text::EditableText::new(""),
            Node { width: px(260), height: px(40), ..default() },
            BackgroundColor(Color::srgb(0.1, 0.15, 0.1)),
            ChildOf(pages),
        ))
        .observe(|click: On<PointerClick>, mut focus: ResMut<bevy::input_focus::InputFocus>| focus.set(click.entity, bevy::input_focus::FocusCause::Pressed));
    let desk = commands.spawn((Node { flex_direction: FlexDirection::Column, row_gap: px(80), align_items: AlignItems::Center, ..default() }, ChildOf(root))).id();
    // The feather follows the pointer while dragged. It lets hits through to what lies
    // below it, or it would always be the one hovered and the basket never see the drop.
    commands
        .spawn((
            TestId::new("feather"),
            Dragged::default(),
            Pickable { should_block_lower: false, is_hoverable: true },
            Node { width: px(60), height: px(60), ..default() },
            BackgroundColor(Color::srgb(0.9, 0.9, 0.95)),
            ChildOf(desk),
        ))
        .observe(|drag: On<PointerDrag>, mut feathers: Query<(&mut Dragged, &mut Node)>| {
            let Ok((mut dragged, mut node)) = feathers.get_mut(drag.entity) else { return };
            dragged.0 += drag.delta;
            node.left = px(dragged.0.x);
            node.top = px(dragged.0.y);
        });
    commands
        .spawn((TestId::new("basket"), Node { width: px(120), height: px(80), ..default() }, BackgroundColor(Color::srgb(0.55, 0.4, 0.25)), ChildOf(desk)))
        .observe(|drop: On<PointerDragDrop>, ids: Query<&TestId>, mut journal: ResMut<Journal>| {
            if ids.get(drop.dropped).is_ok_and(|id| id.as_str() == "feather") { journal.feather_in_basket = true; }
        });
}

fn move_player(keys: Res<ButtonInput<KeyCode>>, gamepads: Query<&Gamepad>, time: Res<Time>, mut player: Single<&mut Transform, With<Player>>) {
    let mut dir: Vec2 = gamepads.iter().map(Gamepad::left_stick).sum();
    if keys.pressed(KeyCode::KeyW) || keys.pressed(KeyCode::ArrowUp) { dir.y += 1.0; }
    if keys.pressed(KeyCode::KeyS) || keys.pressed(KeyCode::ArrowDown) { dir.y -= 1.0; }
    if keys.pressed(KeyCode::KeyD) || keys.pressed(KeyCode::ArrowRight) { dir.x += 1.0; }
    if keys.pressed(KeyCode::KeyA) || keys.pressed(KeyCode::ArrowLeft) { dir.x -= 1.0; }
    // A stick tilted part way moves the player part speed, and keys and stick together
    // never move it faster than full speed.
    player.translation += (dir.clamp_length_max(1.0) * SPEED * time.delta_secs()).extend(0.0);
}

fn collect_seeds(mut commands: Commands, player: Single<&Transform, With<Player>>, seeds: Query<(Entity, &Transform), With<Seed>>, mut score: ResMut<Score>) {
    for (seed, at) in &seeds {
        if at.translation.truncate().distance(player.translation.truncate()) < 22.0 {
            commands.entity(seed).despawn();
            score.seeds += 1;
        }
    }
}

fn update_hud(score: Res<Score>, mut hud: Single<&mut Text, With<HudText>>) {
    hud.0 = format!("Seeds {}/{}   Birds {}/{}", score.seeds, SEEDS.len(), score.birds, BIRDS.len());
}

fn back_to_menu(keys: Res<ButtonInput<KeyCode>>, mut next: ResMut<NextState<Screen>>) {
    if keys.just_pressed(KeyCode::Escape) { next.set(Screen::Menu); }
}
