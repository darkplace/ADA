use bevy::prelude::{Resource, Vec2};
use serde::Deserialize;

pub const WIDTH: u32 = 960;
pub const HEIGHT: u32 = 540;
pub const SIZE: Vec2 = Vec2::splat(32.0);
pub const CANVAS: Vec2 = Vec2::new(WIDTH as f32, HEIGHT as f32);

#[derive(Deserialize)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

impl Point {
    pub fn rect(&self) -> Rect {
        Rect::new(Vec2::new(self.x, self.y), SIZE)
    }
}

#[derive(Deserialize)]
pub struct Wall {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Wall {
    pub fn rect(&self) -> Rect {
        Rect::new(Vec2::new(self.x, self.y), Vec2::new(self.w, self.h))
    }
}

#[derive(Deserialize, Resource)]
pub struct Level {
    pub player: Point,
    pub walls: Vec<Wall>,
    pub items: Vec<Point>,
    pub exit: Point,
}

#[derive(Clone, Copy)]
pub struct Rect {
    pub min: Vec2,
    pub max: Vec2,
}

impl Rect {
    pub fn new(min: Vec2, size: Vec2) -> Self {
        Self {
            min,
            max: min + size,
        }
    }

    pub fn overlaps(self, other: Self) -> bool {
        self.min.cmplt(other.max).all() && other.min.cmplt(self.max).all()
    }

    fn fits(self) -> bool {
        self.min.is_finite()
            && self.min.cmpge(Vec2::ZERO).all()
            && self.max.cmpgt(self.min).all()
            && self.max.cmple(CANVAS).all()
    }
}

impl Level {
    pub fn parse(json: &[u8]) -> Result<Self, String> {
        let level: Self = serde_json::from_slice(json).map_err(|error| error.to_string())?;
        let player = level.player.rect();
        if !player.fits() {
            return Err("player is outside the level".into());
        }
        if !level.exit.rect().fits() {
            return Err("exit is outside the level".into());
        }
        for (index, item) in level.items.iter().enumerate() {
            if !item.rect().fits() {
                return Err(format!("item {} is outside the level", index + 1));
            }
        }
        for (index, wall) in level.walls.iter().enumerate() {
            let wall = wall.rect();
            if !wall.fits() {
                return Err(format!("wall {} has invalid bounds", index + 1));
            }
            if wall.overlaps(player) {
                return Err(format!("wall {} overlaps the player", index + 1));
            }
        }
        Ok(level)
    }
}

