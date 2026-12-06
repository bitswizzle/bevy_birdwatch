//! Where pointer and touch actions go: a position, or where a selector's entity shows.
//! Touch input needs no picking, so points live apart from the pointer actions, which do.

use bevy::prelude::*;

use crate::{select, DriveError, Driver, Select};

/// Where a pointer or touch action points: at an entity a selector finds, or at a position
/// in pixels of a shot from its top left. A shot has the window's physical size, so these
/// are the window's physical pixels, which are its logical ones times its scale factor. A
/// position read off a shot is the one to point at, whatever the scale factor.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Point {
    /// Where the one entity this selector matches shows.
    Selected(Select),
    /// This position.
    At(Vec2),
}

impl From<Select> for Point {
    fn from(selector: Select) -> Self {
        Self::Selected(selector)
    }
}

impl From<Entity> for Point {
    fn from(entity: Entity) -> Self {
        Self::Selected(entity.into())
    }
}

impl From<Vec2> for Point {
    fn from(position: Vec2) -> Self {
        Self::At(position)
    }
}

impl Point {
    /// The call `name` on this point as the report writes it: `click(200, 150)` for a
    /// position, `point_at(name:"Robin")` for a selector.
    pub(crate) fn call_text(&self, name: &str) -> String {
        match self {
            Self::At(_) => format!("{name}{self}"),
            Self::Selected(_) => format!("{name}({self})"),
        }
    }
}

impl std::fmt::Display for Point {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Selected(selector) => write!(f, "{selector}"),
            Self::At(at) => write!(f, "({}, {})", at.x, at.y),
        }
    }
}

impl Driver {
    /// The position `point` names, noted in the report with the entity it resolved to.
    pub(crate) fn resolve(&mut self, point: &Point) -> Result<Vec2, DriveError> {
        let selector = match point {
            Point::At(at) => {
                self.report().resolved(format!("({:.0}, {:.0})", at.x, at.y));
                return Ok(*at);
            }
            Point::Selected(selector) => selector,
        };
        let world = self.app.world_mut();
        let entity = select::find(world, selector)?;
        let at = select::screen_position(world, entity).ok_or_else(|| DriveError::OffScreen { selector: selector.to_string() })?;
        self.report().resolved(format!("{entity} at ({:.0}, {:.0})", at.x, at.y));
        Ok(at)
    }
}
