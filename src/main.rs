pub mod app_launcher;

use crate::app_launcher::AppLauncher;
use clap::Parser;
use glam::{Quat, Vec3, vec3};
use serde::{Deserialize, Serialize};
use stardust_xr_asteroids::{
    ClientState, Context, CustomElement, Entity, Migrate, Reify, Tasker, Transformable,
    client::run,
    components::Grabbable,
    elements::{BeamQuery, Lines, Spatial, Text, Tracked},
};
use stardust_xr_fusion::{
    client::FrameInfo,
    drawable::{Line, LinePoint, XAlign, YAlign},
    fields::Shape,
    types::rgba_linear,
};
use stardust_xr_molecules::derezzable::protocol::Derezzable;
use std::{
    f32::consts::{FRAC_PI_2, PI, TAU},
    str::FromStr,
};
use tracing::debug;

#[derive(Debug, Parser)]
#[command(version, about, long_about = None)]
pub struct Args {
    #[arg(short, long, default_value_t = 0.5)]
    actions_length: f32,
    #[arg(short, long, conflicts_with = "actions_length")]
    segment_length: Option<f32>,
    /// Hand/Left, Hand/Right, Controller/Left or Controller/Right
    target: Target,
    commands: Vec<String>,
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt().init();

    run::<PalmLauncher>(&[]).await.unwrap();
}

#[derive(Debug, Serialize, Deserialize)]
enum Size {
    // length of the entire row of actions, split evenly
    ActionsLength(f32),
    // length of the deadzone and each action individually
    SegmentLength(f32),
}
impl Default for Size {
    fn default() -> Self {
        Self::ActionsLength(0.5)
    }
}

#[derive(Debug, Serialize, Deserialize, Default)]
enum Action {
    #[default]
    Nothing,
    Command(String),
    Derez,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
enum Target {
    #[default]
    HandLeft,
    HandRight,
    ControllerLeft,
    ControllerRight,
}
impl FromStr for Target {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "Hand/Left" => Ok(Self::HandLeft),
            "Hand/Right" => Ok(Self::HandRight),
            "Controller/Left" => Ok(Self::ControllerLeft),
            "Controller/Right" => Ok(Self::ControllerRight),
            _ => Err(s.to_string()),
        }
    }
}
impl Target {
    fn spatial_ref_info(&self) -> &'static str {
        match self {
            Target::HandLeft => "stardust-hand/palm/left",
            Target::HandRight => "stardust-hand/palm/right",
            // TODO: maybe attach this to grip_surface?
            Target::ControllerLeft => "stardust-controller/grip/left",
            Target::ControllerRight => "stardust-controller/grip/right",
        }
    }
    fn mirrored(&self) -> bool {
        matches!(self, Target::HandRight | Target::ControllerRight)
    }
    /// offsets are authored for the left side, openxr's right side spaces are the left's
    /// mirrored with their local X flipped, so mirroring across X gives the matching pose
    fn mirror(&self, p: Vec3, r: Quat) -> (Vec3, Quat) {
        if self.mirrored() {
            (vec3(-p.x, p.y, p.z), Quat::from_xyzw(r.x, -r.y, -r.z, r.w))
        } else {
            (p, r)
        }
    }
    fn offset(&self) -> (Vec3, Quat) {
        match self {
            Target::HandLeft | Target::HandRight => self.mirror(
                vec3(0.0, -0.03, 0.0),
                Quat::from_rotation_x(FRAC_PI_2) * Quat::from_rotation_z(FRAC_PI_2),
            ),
            Target::ControllerLeft | Target::ControllerRight => {
                self.mirror(vec3(0.03, -0.00, 0.00), Quat::from_rotation_x(-FRAC_PI_2))
            }
        }
    }
    fn launch_yaw(&self) -> f32 {
        match self {
            Target::HandLeft | Target::HandRight => PI,
            Target::ControllerLeft | Target::ControllerRight => 0.0,
        }
    }
    fn text_rot(&self) -> Quat {
        self.mirror(Vec3::ZERO, Quat::from_rotation_z(FRAC_PI_2)).1
    }
}
#[derive(Debug, Serialize, Deserialize, Default)]
struct PalmLauncher {
    size: Size,
    target: Target,
    pos: Vec3,
    rot: Quat,
    state: Action,
    #[serde(skip)]
    launching: Option<(String, Vec3)>,
    commands: Vec<String>,
    visible: bool,
}

impl Reify for PalmLauncher {
    fn reify(
        &self,
        context: &Context,
        _tasks: impl Tasker<Self>,
        _props: (),
    ) -> impl stardust_xr_asteroids::Element<Self> {
        let name = self.target.spatial_ref_info();
        // TODO: the coordinate space this makes is kinda terrible, should probabl be fixed
        let (pos, rot) = self.target.offset();
        Tracked::new(name, |state: &mut PalmLauncher, tracked| {
            debug!("tracked state changed: {tracked}");
            state.visible = tracked;
            state.pos = Vec3::ZERO;
            state.rot = Quat::IDENTITY;
            state.state = Action::Nothing;
        })
        .build()
        // .child(Axes::default().build())
        .maybe_child(self.visible.then(|| {
            let color = match &self.state {
                Action::Nothing => context.accent_color.color() * rgba_linear!(0.1, 0.1, 0.1, 1.0),
                Action::Command(_) => {
                    context.accent_color.color() * rgba_linear!(0.8, 0.8, 0.8, 1.0)
                }
                Action::Derez => rgba_linear!(1., 0., 0., 1.),
            };
            Spatial::default()
                .pos(pos)
                .rot(rot)
                .build()
                // .child(Axes::default().build())
                .child(
                    Lines::new([Line {
                        points: vec![
                            LinePoint {
                                point: Vec3::ZERO.into(),
                                thickness: 0.001,
                                color,
                            },
                            LinePoint {
                                point: self.pos.into(),
                                thickness: 0.001,
                                color,
                            },
                        ],
                        cyclic: false,
                    }])
                    .build(),
                )
                .maybe_child(if let Action::Command(cmd) = &self.state {
                    let quat = Quat::from_rotation_arc(Vec3::Y, self.pos.normalize())
                        * self.target.text_rot();
                    Some(
                        Text::new(cmd)
                            .rot(quat)
                            .pos((self.pos * 0.5) + (quat.mul_vec3(Vec3::Y * 0.0025)))
                            .align_x(XAlign::Center)
                            .align_y(YAlign::Bottom)
                            .build(),
                    )
                } else {
                    None
                })
                .maybe_child(matches!(self.state, Action::Command(_)).then(|| {
                    let (u, v) = self.pos.normalize().any_orthonormal_pair();
                    Lines::new([Line {
                        points: (0..16)
                            .map(|i| {
                                let (s, c) = (i as f32 * TAU / 16.0).sin_cos();
                                LinePoint {
                                    // hugs the main line, its inner edge on the line's surface
                                    point: ((u * c + v * s) * 0.001).into(),
                                    thickness: 0.001,
                                    color,
                                }
                            })
                            .collect(),
                        cyclic: true,
                    }])
                    .pos(self.pos * 0.5)
                    .build()
                }))
                .maybe_child(self.launching.as_ref().map(|(cmd, pos)| {
                    AppLauncher::new(cmd, *pos)
                        .yaw(self.target.launch_yaw())
                        .done(|state: &mut Self| state.launching = None)
                        .build()
                }))
                .maybe_child(matches!(self.state, Action::Derez).then(|| {
                    BeamQuery::new(
                        Vec3::ZERO,
                        self.pos.normalize(),
                        |_: &mut Self, _, _, _, (derezzable,): (Derezzable,), _| {
                            _ = derezzable.derez();
                        },
                        |_, _, _| {},
                        |_, _, _| {},
                        |_, _| {},
                    )
                    .max_length(self.pos.length())
                    .build()
                }))
                .child(
                    Entity::new(Shape::Cylinder {
                        length: 0.02,
                        radius: 0.002,
                    })
                    .pos(self.pos)
                    .rot(self.rot)
                    .component(
                        Grabbable::new(|state: &mut PalmLauncher, pose| {
                            state.pos = pose.position.into();
                            state.rot = pose.orientation.into()
                        })
                        .max_distance(0.03f32)
                        .grab_stop(|state: &mut PalmLauncher| {
                            if let Action::Command(cmd) = &state.state {
                                state.launching = Some((cmd.clone(), state.pos * 0.5));
                            }
                            state.pos = Vec3::ZERO;
                            state.rot = Quat::IDENTITY;
                            debug!("grab stopped");
                            state.state = Action::Nothing;
                        }),
                    )
                    .build()
                    .child(
                        Lines::new([Line {
                            points: vec![
                                LinePoint {
                                    point: vec3(0.0, -0.01, 0.0).into(),
                                    thickness: 0.002,
                                    color: rgba_linear!(1., 1., 1., 1.),
                                },
                                LinePoint {
                                    point: vec3(0.0, 0.01, 0.0).into(),
                                    thickness: 0.002,
                                    color: rgba_linear!(1., 1., 1., 1.),
                                },
                            ],
                            cyclic: false,
                        }])
                        .build(),
                    ),
                )
        }))
    }
}
impl ClientState for PalmLauncher {
    const APP_ID: &'static str = "org.stardustxr.PalmLauncher";

    fn initial_state_update(&mut self) {
        let args = Args::parse();
        self.size = match args.segment_length {
            Some(l) => Size::SegmentLength(l),
            None => Size::ActionsLength(args.actions_length),
        };
        self.target = args.target;
        self.commands = args.commands;
    }

    fn on_frame(&mut self, _ctx: &Context, _info: &FrameInfo) {
        let v = match self.size {
            Size::ActionsLength(l) => l / self.commands.len() as f32,
            Size::SegmentLength(l) => l,
        };
        let index = (self.pos.length() / v).floor() as usize;
        self.state = if index == 0 {
            Action::Nothing
        } else if index > self.commands.len() {
            Action::Derez
        } else {
            let index = index - 1;
            Action::Command(self.commands[index].clone())
        }
    }
}
impl Migrate for PalmLauncher {
    type Old = Self;
}
