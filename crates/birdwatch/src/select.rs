//! Selectors: which entities a driver action targets.

use std::{borrow::Cow, fmt};

use bevy::{
    camera::{visibility::RenderLayers, RenderTarget},
    prelude::*,
};

use crate::{headless::OffscreenTarget, DriveError};

/// A label a game puts on an entity so drivers can find it with [`Select::id`]. The label
/// need not be visible or unique: a selector that matches several entities is an error
/// listing them. It costs one string per labelled entity, so it can stay in release builds.
#[derive(Component, Clone, Debug, PartialEq, Eq, Hash)]
pub struct TestId(Cow<'static, str>);

impl TestId {
    /// Labels an entity `id`, from a literal or an owned string.
    pub fn new(id: impl Into<Cow<'static, str>>) -> Self {
        Self(id.into())
    }

    /// The label, as [`Select::id`] compares it.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Which entities an action targets: by test id, name, visible text, or component, as
/// many as match, optionally within one entity's subtree and narrowed to one of them by
/// position. Matches come in entity order, which repeats on every run of a game that
/// spawns the same entities in the same order, though it is not spawn order once Bevy
/// reuses a despawned entity's slot.
///
/// An action needs exactly one match. When a selector matches none, or several without
/// [`Select::nth`], the action fails with an error that lists the candidates.
#[derive(Clone, Debug)]
pub struct Select {
    kind: Kind,
    within: Option<Box<Select>>,
    nth: Option<usize>,
}

#[derive(Clone, Debug)]
enum Kind {
    Id(String),
    Name(String),
    #[cfg(feature = "ui")]
    Text(String),
    With { all: fn(&mut World) -> Vec<Entity>, type_name: &'static str },
    Entity(Entity),
}

impl Select {
    /// Entities whose [`TestId`] reads `id`.
    pub fn id(id: impl Into<String>) -> Self {
        Self::of(Kind::Id(id.into()))
    }

    /// Entities whose Bevy `Name` reads `name`.
    pub fn name(name: impl Into<String>) -> Self {
        Self::of(Kind::Name(name.into()))
    }

    /// Visible UI text nodes reading exactly `text`. A click on one lands on the text and
    /// reaches the button around it through Bevy's event bubbling. Visible means Bevy's
    /// inherited visibility, so text clipped or scrolled out of its node still matches.
    #[cfg(feature = "ui")]
    pub fn text(text: impl Into<String>) -> Self {
        Self::of(Kind::Text(text.into()))
    }

    /// Entities with component `C`.
    pub fn with<C: Component>() -> Self {
        Self::of(Kind::With { all: all_with::<C>, type_name: std::any::type_name::<C>() })
    }

    /// Only matches inside the subtree of the one entity `ancestor` selects, not counting
    /// that entity itself.
    pub fn within(mut self, ancestor: Select) -> Self {
        self.within = Some(Box::new(ancestor));
        self
    }

    /// Only the match at `index`, counting from 0 in entity order.
    pub fn nth(mut self, index: usize) -> Self {
        self.nth = Some(index);
        self
    }

    fn of(kind: Kind) -> Self {
        Self { kind, within: None, nth: None }
    }
}

impl From<Entity> for Select {
    fn from(entity: Entity) -> Self {
        Self::of(Kind::Entity(entity))
    }
}

/// The selector as text, such as `text:"OK" in id:"right-panel"`, for reports and errors.
impl fmt::Display for Select {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            Kind::Id(id) => write!(f, "id:{id:?}")?,
            Kind::Name(name) => write!(f, "name:{name:?}")?,
            #[cfg(feature = "ui")]
            Kind::Text(text) => write!(f, "text:{text:?}")?,
            Kind::With { type_name, .. } => write!(f, "with:{type_name}")?,
            Kind::Entity(entity) => write!(f, "entity:{entity}")?,
        }
        if let Some(index) = self.nth { write!(f, "[{index}]")?; }
        if let Some(ancestor) = &self.within { write!(f, " in {ancestor}")?; }
        Ok(())
    }
}

/// An entity a selector matched or could have matched, as an error lists it.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Candidate {
    /// The entity.
    pub entity: Entity,
    /// Its [`TestId`], if it has one.
    pub test_id: Option<String>,
    /// Its Bevy `Name`, if it has one.
    pub name: Option<String>,
    /// Its UI text, if it is a text node.
    pub text: Option<String>,
    /// Where it shows, in pixels of a shot from its top left, if it shows.
    pub position: Option<Vec2>,
}

/// Errors list at most this many candidates, so a selector such as `with::<Transform>()`
/// does not produce an error message of thousands of entities.
const MAX_CANDIDATES: usize = 50;

fn all_with<C: Component>(world: &mut World) -> Vec<Entity> {
    world.query_filtered::<Entity, With<C>>().iter(world).collect()
}

/// Every entity `select` matches, in entity order.
pub(crate) fn find_all(world: &mut World, select: &Select) -> Result<Vec<Entity>, DriveError> {
    let mut found = scoped(world, select, true)?;
    if let Some(index) = select.nth { found = found.get(index).copied().into_iter().collect(); }
    Ok(found)
}

/// The entities of `select`'s kind, only matching ones or all of them, inside its
/// `within` scope, in entity order.
fn scoped(world: &mut World, select: &Select, matching: bool) -> Result<Vec<Entity>, DriveError> {
    let mut found = of_kind(world, &select.kind, matching);
    if let Some(ancestor) = &select.within {
        let ancestor = find(world, ancestor)?;
        found.retain(|entity| descends_from(world, *entity, ancestor));
    }
    found.sort_unstable();
    Ok(found)
}

/// The one entity `select` matches. Fails listing the candidates when it matches none or
/// several.
pub(crate) fn find(world: &mut World, select: &Select) -> Result<Entity, DriveError> {
    let found = find_all(world, select)?;
    let describe_all = |world: &mut World, entities: Vec<Entity>| entities.into_iter().take(MAX_CANDIDATES).map(|entity| describe(world, entity)).collect();
    match found[..] {
        [entity] => Ok(entity),
        // What the selector could have matched: the same kind of entity, any value.
        [] => {
            let near = scoped(world, select, false)?;
            Err(DriveError::NoMatch { selector: select.to_string(), candidates: describe_all(world, near) })
        }
        _ => Err(DriveError::Ambiguous { selector: select.to_string(), count: found.len(), matches: describe_all(world, found) }),
    }
}

/// The entities of `kind`'s sort, all of them, or only those whose value matches.
fn of_kind(world: &mut World, kind: &Kind, matching: bool) -> Vec<Entity> {
    match kind {
        Kind::Id(id) => world.query::<(Entity, &TestId)>().iter(world).filter(|(_, t)| !matching || t.as_str() == id).map(|(e, _)| e).collect(),
        Kind::Name(name) => world.query::<(Entity, &Name)>().iter(world).filter(|(_, n)| !matching || n.as_str() == name).map(|(e, _)| e).collect(),
        #[cfg(feature = "ui")]
        Kind::Text(text) => world
            .query::<(Entity, &Text, &InheritedVisibility)>()
            .iter(world)
            .filter(|(_, t, visible)| visible.get() && (!matching || t.0 == *text))
            .map(|(e, _, _)| e)
            .collect(),
        Kind::With { all, .. } => all(world),
        Kind::Entity(entity) => world.get_entity(*entity).map(|e| e.id()).into_iter().collect(),
    }
}

fn descends_from(world: &World, entity: Entity, ancestor: Entity) -> bool {
    let mut at = entity;
    while let Some(parent) = world.get::<ChildOf>(at) {
        if parent.parent() == ancestor { return true; }
        at = parent.parent();
    }
    false
}

/// `entity` as an error lists it.
fn describe(world: &mut World, entity: Entity) -> Candidate {
    let position = screen_position(world, entity);
    #[cfg(feature = "ui")]
    let text = label(world, entity);
    #[cfg(not(feature = "ui"))]
    let text = None;
    Candidate {
        entity,
        test_id: world.get::<TestId>(entity).map(|t| t.as_str().to_string()),
        name: world.get::<Name>(entity).map(|n| n.as_str().to_string()),
        text,
        position,
    }
}

/// A visible UI node with a test id, a name, or text, and how many listed nodes it sits
/// inside, as the `birdwatch ui` command lists the screen.
#[cfg(all(feature = "ui", feature = "serve"))]
pub(crate) struct Outlined {
    pub(crate) depth: usize,
    pub(crate) id: Option<String>,
    pub(crate) name: Option<String>,
    pub(crate) text: Option<String>,
    /// Centre and size in pixels of a shot.
    pub(crate) rect: [f32; 4],
}

/// The visible UI nodes that have a test id, a name, or text, depth first from each root
/// in entity order and through children in layout order, each after the listed node it
/// sits in. Nodes without any of the three
/// are left out, and their children count their depth from the nearest listed ancestor,
/// so the outline keeps the screen's structure without its layout boxes.
#[cfg(all(feature = "ui", feature = "serve"))]
pub(crate) fn outline(world: &mut World) -> Vec<Outlined> {
    let mut roots: Vec<Entity> = world.query_filtered::<Entity, (With<Node>, Without<ChildOf>)>().iter(world).collect();
    roots.sort_unstable();
    let mut listed = Vec::new();
    for root in roots { outline_from(world, root, 0, &mut listed); }
    listed
}

#[cfg(all(feature = "ui", feature = "serve"))]
fn outline_from(world: &World, entity: Entity, depth: usize, listed: &mut Vec<Outlined>) {
    if world.get::<InheritedVisibility>(entity).is_some_and(|visible| !visible.get()) { return; }
    let id = world.get::<TestId>(entity).map(|t| t.as_str().to_string());
    let name = world.get::<Name>(entity).map(|n| n.as_str().to_string());
    let text = world.get::<Text>(entity).map(|t| t.0.clone());
    // The outline is in the pointer's pixels, a shot's, so a rect's centre is where a
    // click lands (see `ui_box`).
    let rect = ui_box(world, entity).map_or([0.0; 4], |(centre, size)| [centre.x, centre.y, size.x, size.y]);
    // A node laid out to no size, such as one with `Display::None` or a prompt waiting
    // for a target, shows nothing, though its visibility is inherited as visible.
    if rect[2] <= 0.0 || rect[3] <= 0.0 { return; }
    let shown = id.is_some() || name.is_some() || text.is_some();
    if shown { listed.push(Outlined { depth, id, name, text, rect }); }
    // `Children` is in layout order, which is the order the screen shows them in.
    let Some(children) = world.get::<Children>(entity) else { return };
    for child in children.iter() { outline_from(world, child, depth + usize::from(shown), listed); }
}

/// The centre and size of UI node `entity` in pixels of a shot, or `None` for an entity
/// that is no laid-out UI node.
///
/// A shot's pixels are the image's physical ones. Bevy lays UI out in the render
/// target's physical pixels, at its scale factor times `UiScale`, from the top left of
/// the UI camera's viewport, and its UI picking takes pointer positions less that
/// viewport's origin (bevy_ui 0.20, `picking_backend.rs`). So a node's transform plus the
/// viewport's physical origin is in a shot's pixels. Scaling the transform by
/// `ComputedNode::inverse_scale_factor` gave logical pixels divided by `UiScale` too, and
/// a game with a `UiScale` other than 1 had every click land off its node.
#[cfg(feature = "ui")]
fn ui_box(world: &World, entity: Entity) -> Option<(Vec2, Vec2)> {
    let (node, transform) = (world.get::<ComputedNode>(entity)?, world.get::<UiGlobalTransform>(entity)?);
    let origin = world
        .get::<bevy::ui::ComputedUiTargetCamera>(entity)
        .and_then(|target| target.get())
        .and_then(|camera| world.get::<Camera>(camera)?.physical_viewport_rect())
        .map_or(Vec2::ZERO, |viewport| viewport.min.as_vec2());
    Some((transform.translation + origin, node.size()))
}

/// The UI text `entity` reads: its own, or for a button the first text below it, which
/// is its label.
#[cfg(feature = "ui")]
fn label(world: &World, entity: Entity) -> Option<String> {
    if let Some(text) = world.get::<Text>(entity) { return Some(text.0.clone()); }
    world.get::<Children>(entity)?.iter().find_map(|child| label(world, child))
}

/// Where `entity` shows, in pixels of a shot from its top left: a
/// UI node's centre, or a world entity's position through the highest-order active camera
/// that draws to the image, shares a render layer with it, and has it in view. Cameras of
/// one order go greater `Entity` first, the tie-break Bevy's UI uses to choose its camera.
///
/// A shot's pixels are the image's physical ones, which `ui_box` places a UI node in. A
/// camera projects world positions to logical pixels from the target's top left, its
/// viewport's origin included (bevy_camera 0.20, `Camera::world_to_viewport`), which its
/// target's scale factor turns into physical ones (#98).
pub(crate) fn screen_position(world: &mut World, entity: Entity) -> Option<Vec2> {
    #[cfg(feature = "ui")]
    if let Some((centre, _)) = ui_box(world, entity) { return Some(centre); }
    let at = world.get::<GlobalTransform>(entity)?.translation();
    let layers = world.get::<RenderLayers>(entity).cloned().unwrap_or_default();
    let image = world.get_resource::<OffscreenTarget>()?.image.clone();
    let mut cameras: Vec<((isize, Entity), Camera, GlobalTransform)> = world
        .query::<(Entity, &Camera, &GlobalTransform, &RenderTarget, Option<&RenderLayers>)>()
        .iter(world)
        // Bevy's picking casts no rays through an inactive camera (bevy_picking 0.20,
        // `RayMap::repopulate`), so a click placed through one would hit nothing.
        .filter(|(_, camera, _, _, _)| camera.is_active)
        .filter(|(_, _, _, target, _)| matches!(target, RenderTarget::Image(i) if i.handle == image))
        .filter(|(_, _, _, _, seen)| seen.cloned().unwrap_or_default().intersects(&layers))
        .map(|(entity, camera, view, _, _)| ((camera.order, entity), camera.clone(), *view))
        .collect();
    cameras.sort_by_key(|(order, _, _)| std::cmp::Reverse(*order));
    cameras.iter().find_map(|(_, camera, view)| {
        let position = camera.world_to_viewport(view, at).ok()?;
        let shown = camera.logical_viewport_rect().is_none_or(|rect| rect.contains(position));
        shown.then(|| position * camera.target_scaling_factor().unwrap_or(1.0))
    })
}
