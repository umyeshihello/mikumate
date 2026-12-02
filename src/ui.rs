//! Speech bubble that follows the head, and the "no model loaded" hint.

use crate::assets::FONT;
use crate::config::Config;
use crate::desktop::{Desktop, Frame};
use crate::mascot::{CursorPos, HitState, Mate, Model, Say};
use bevy::prelude::*;
use bevy::ui::UiGlobalTransform;
use bevy_vrm1::prelude::HeadBoneEntity;

const TEAL: Color = Color::srgb(0.224, 0.773, 0.733); // #39c5bb
const INK: Color = Color::srgb(0.106, 0.231, 0.247); // #1b3b3f

#[derive(Component)]
pub struct Bubble;
#[derive(Component)]
pub struct BubbleText;
#[derive(Component)]
pub struct BubbleTail;
#[derive(Component)]
pub struct Hint;

pub fn setup(mut commands: Commands, mut fonts: ResMut<Assets<Font>>) {
    let font = fonts.add(Font::from_bytes(FONT.to_vec()));
    commands
        .spawn((
            Bubble,
            Node {
                position_type: PositionType::Absolute,
                display: Display::None,
                max_width: Val::Px(240.0),
                padding: UiRect::axes(Val::Px(14.0), Val::Px(8.0)),
                border: UiRect::all(Val::Px(2.0)),
                border_radius: BorderRadius::all(Val::Px(16.0)),
                justify_content: JustifyContent::Center,
                ..default()
            },
            BackgroundColor(Color::WHITE),
            BorderColor::all(TEAL),
            BoxShadow::new(Color::srgba(0.0, 0.0, 0.0, 0.18), Val::Px(0.0), Val::Px(3.0), Val::Px(0.0), Val::Px(10.0)),
        ))
        .with_children(|b| {
            b.spawn((
                BubbleText,
                Text::new(""),
                TextFont { font: font.clone().into(), font_size: FontSize::Px(15.0), ..default() },
                TextColor(INK),
                TextLayout::justify(Justify::Center),
            ));
            b.spawn((
                BubbleTail,
                Node {
                    position_type: PositionType::Absolute,
                    bottom: Val::Px(-15.0),
                    left: Val::Percent(50.0),
                    margin: UiRect::left(Val::Px(-7.0)),
                    ..default()
                },
                Text::new("▼"),
                TextFont { font: font.clone().into(), font_size: FontSize::Px(14.0), ..default() },
                TextColor(TEAL),
            ));
        });
    commands
        .spawn((
            Hint,
            Node {
                position_type: PositionType::Absolute,
                left: Val::Percent(50.0),
                top: Val::Percent(40.0),
                display: Display::None,
                padding: UiRect::axes(Val::Px(26.0), Val::Px(18.0)),
                border: UiRect::all(Val::Px(2.0)),
                border_radius: BorderRadius::all(Val::Px(14.0)),
                ..default()
            },
            UiTransform::from_translation(Val2::percent(-50.0, -50.0)),
            BackgroundColor(Color::srgba(0.078, 0.157, 0.173, 0.92)),
            BorderColor::all(TEAL),
        ))
        .with_child((
            Text::new(
                "No VRM model loaded yet.\nClick here to choose a Miku .vrm file\n(or put one in the \"models\" folder next to the app)",
            ),
            TextFont { font: font.into(), font_size: FontSize::Px(15.0), ..default() },
            TextColor(Color::WHITE),
            TextLayout::justify(Justify::Center),
        ));
}

/// Show a new line (`cfg.bubbles` gates the bubble; voices are handled in `voice.rs`).
pub fn show(mut says: MessageReader<Say>, cfg: Res<Config>, mut mate: ResMut<Mate>, mut text: Query<&mut Text, With<BubbleText>>) {
    for s in says.read() {
        if cfg.bubbles
            && !s.text.is_empty()
            && let Ok(mut t) = text.single_mut()
        {
            t.0.clone_from(&s.text);
            mate.bubble_t = 3.2;
        }
    }
}

pub fn place_bubble(
    time: Res<Time>,
    mut mate: ResMut<Mate>,
    model: Res<Model>,
    cfg: Res<Config>,
    desk: Res<Desktop>,
    frame: Res<Frame>,
    heads: Query<&HeadBoneEntity>,
    gt: Query<&GlobalTransform>,
    mut bubble: Query<(&mut Node, &ComputedNode, &mut BackgroundColor, &mut BorderColor, &mut BoxShadow), With<Bubble>>,
    mut texts: Query<&mut TextColor, Or<(With<BubbleText>, With<BubbleTail>)>>,
    tails: Query<(), With<BubbleTail>>,
    text_entities: Query<Entity, Or<(With<BubbleText>, With<BubbleTail>)>>,
) {
    let Ok((mut node, computed, mut bg, mut border, mut shadow)) = bubble.single_mut() else { return };
    let head = model.vrm.filter(|_| model.ready).and_then(|v| heads.get(v).ok()).and_then(|h| gt.get(h.0).ok());
    if mate.bubble_t <= 0.0 || head.is_none() {
        if node.display != Display::None {
            node.display = Display::None;
        }
        return;
    }
    mate.bubble_t -= time.delta_secs();
    let ppm = mate.ppm;
    let Some(head) = head else { return };
    // Head in desktop units (y down), then in window logical pixels.
    let h = head.translation() * ppm;
    let local = (Vec2::new(h.x, -h.y) - frame.0.min) * desk.primary().ui_scale;
    let size = computed.size() * computed.inverse_scale_factor();
    #[allow(clippy::cast_precision_loss)]
    let top = local.y - cfg.size as f32 * 0.17;
    node.display = Display::Flex;
    node.left = Val::Px(local.x - size.x / 2.0);
    node.top = Val::Px(top - size.y);
    let a = (mate.bubble_t * 3.0).clamp(0.0, 1.0);
    bg.0 = Color::WHITE.with_alpha(a);
    *border = BorderColor::all(TEAL.with_alpha(a));
    shadow.0[0].color = Color::srgba(0.0, 0.0, 0.0, 0.18 * a);
    for e in &text_entities {
        if let Ok(mut c) = texts.get_mut(e) {
            c.0 = if tails.contains(e) { TEAL } else { INK }.with_alpha(a);
        }
    }
}

pub fn hint(
    model: Res<Model>,
    desk: Res<Desktop>,
    frame: Res<Frame>,
    cursor: Res<CursorPos>,
    mut hit: ResMut<HitState>,
    mut q: Query<(&mut Node, &ComputedNode, &UiGlobalTransform), With<Hint>>,
) {
    let Ok((mut node, computed, gt)) = q.single_mut() else { return };
    let show = model.vrm.is_none();
    let want = if show { Display::Flex } else { Display::None };
    if node.display != want {
        node.display = want;
    }
    // Window logical pixels → desktop units.
    let s = computed.inverse_scale_factor();
    let k = desk.primary().ui_scale;
    let centre = frame.0.min + gt.translation * s / k;
    let half = computed.size() * s / 2.0 / k;
    let over = show && cursor.0.is_some_and(|c| (c - centre).abs().cmple(half).all());
    if hit.over_hint != over {
        hit.over_hint = over;
    }
}
