use bevy::{camera::ScalingMode, prelude::*};

use crate::level::{CANVAS, HEIGHT, Level, Rect, SIZE, WIDTH};

const SPEED: f32 = 220.0;
const EXIT_OPEN: Color = Color::srgb(0.37, 0.81, 0.61);

#[derive(Resource)]
struct Game {
    player: Rect,
    walls: Vec<Rect>,
    exit: Rect,
    remaining: usize,
    won: bool,
}

#[derive(Component)]
struct Player;

#[derive(Component)]
struct Collectible(Rect);

#[derive(Component)]
struct Exit;

pub fn run(level: Level) -> AppExit {
    App::new()
        .insert_resource(ClearColor(Color::srgb(0.06, 0.09, 0.14)))
        .insert_resource(level)
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "ADA Game".into(),
                resolution: (WIDTH, HEIGHT).into(),
                resizable: false,
                ..default()
            }),
            ..default()
        }))
        .add_systems(Startup, setup)
        .add_systems(Update, (play, escape))
        .run()
}

fn transform(rect: Rect, z: f32) -> Transform {
    let center = (rect.min + rect.max - CANVAS) * 0.5;
    Transform::from_xyz(center.x, -center.y, z)
}

fn rectangle(rect: Rect, color: Color, z: f32) -> (Sprite, Transform) {
    (
        Sprite::from_color(color, rect.max - rect.min),
        transform(rect, z),
    )
}

fn setup(mut commands: Commands, level: Res<Level>) {
    let player = level.player.rect();
    let exit = level.exit.rect();
    let walls: Vec<_> = level.walls.iter().map(|wall| wall.rect()).collect();
    let exit_color = if level.items.is_empty() {
        EXIT_OPEN
    } else {
        Color::srgb(0.35, 0.43, 0.51)
    };

    commands.spawn((
        Camera2d,
        Projection::Orthographic(OrthographicProjection {
            scaling_mode: ScalingMode::AutoMin {
                min_width: CANVAS.x,
                min_height: CANVAS.y,
            },
            ..OrthographicProjection::default_2d()
        }),
    ));
    commands.spawn((Exit, rectangle(exit, exit_color, 0.0)));
    for wall in &walls {
        commands.spawn(rectangle(*wall, Color::srgb(0.22, 0.3, 0.42), 1.0));
    }
    for item in &level.items {
        let rect = item.rect();
        commands.spawn((
            Collectible(rect),
            rectangle(rect, Color::srgb(1.0, 0.77, 0.32), 2.0),
        ));
    }
    commands.spawn((Player, rectangle(player, Color::srgb(0.35, 0.72, 1.0), 3.0)));
    commands.insert_resource(Game {
        player,
        walls,
        exit,
        remaining: level.items.len(),
        won: false,
    });
}

fn escape(keys: Res<ButtonInput<KeyCode>>, mut exit: MessageWriter<AppExit>) {
    if keys.just_pressed(KeyCode::Escape) {
        exit.write(AppExit::Success);
    }
}

/// Sweep along one axis, clipping the displacement to the nearest blocking face.
fn move_axis(player: Rect, walls: &[Rect], axis: usize, delta: f32) -> Rect {
    let other = 1 - axis;
    let start = player.min[axis];
    let mut end = (start + delta).clamp(0.0, CANVAS[axis] - SIZE[axis]);
    for wall in walls {
        if player.min[other] >= wall.max[other] || player.max[other] <= wall.min[other] {
            continue;
        }
        if delta > 0.0 && player.max[axis] <= wall.min[axis] {
            end = end.min(wall.min[axis] - SIZE[axis]);
        } else if delta < 0.0 && start >= wall.max[axis] {
            end = end.max(wall.max[axis]);
        }
    }
    let mut position = player.min;
    position[axis] = end;
    Rect::new(position, SIZE)
}

fn play(
    mut commands: Commands,
    keys: Res<ButtonInput<KeyCode>>,
    time: Res<Time>,
    mut game: ResMut<Game>,
    mut player: Single<&mut Transform, With<Player>>,
    mut exit: Single<&mut Sprite, With<Exit>>,
    items: Query<(Entity, &Collectible)>,
) {
    if game.won {
        return;
    }

    let pressed = |first, second| {
        if keys.any_pressed([first, second]) {
            1.0
        } else {
            0.0
        }
    };
    let direction = Vec2::new(
        pressed(KeyCode::ArrowRight, KeyCode::KeyD) - pressed(KeyCode::ArrowLeft, KeyCode::KeyA),
        pressed(KeyCode::ArrowDown, KeyCode::KeyS) - pressed(KeyCode::ArrowUp, KeyCode::KeyW),
    );
    // Bound the step after a long frame so a collectible cannot be skipped.
    let step = direction.normalize_or_zero() * SPEED * time.delta_secs().min(1.0 / 30.0);
    game.player = move_axis(game.player, &game.walls, 0, step.x);
    game.player = move_axis(game.player, &game.walls, 1, step.y);
    **player = transform(game.player, 3.0);

    for (entity, item) in &items {
        if game.player.overlaps(item.0) {
            commands.entity(entity).despawn();
            game.remaining -= 1;
        }
    }
    if game.remaining == 0 {
        exit.color = EXIT_OPEN;
        if game.player.overlaps(game.exit) {
            game.won = true;
            commands.spawn((
                Sprite::from_color(Color::srgba(0.06, 0.09, 0.14, 0.93), CANVAS),
                Transform::from_xyz(0.0, 0.0, 4.0),
            ));
            commands.spawn((
                Text2d::new("Victory!"),
                TextFont {
                    font_size: FontSize::Px(48.0),
                    ..default()
                },
                Transform::from_xyz(0.0, 0.0, 5.0),
            ));
        }
    }
}
