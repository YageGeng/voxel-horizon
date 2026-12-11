//! Reads animation JSON, whose values come in many shapes: a number, a Molang string, an
//! array of either, a keyframe object with `pre`/`post`, or a map of keyframes by time.

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::Value as Json;

use super::{
    Animation, AnimationError, AnimationSet, BoneTrack, Channel, CompileCtx,
    Keyframe, LoopMode, Property, Scalar,
};
use crate::geometry::Skeleton;
use crate::molang::Program;

impl AnimationSet {
    /// Reads every animation in `bytes` for `skeleton`, compiling Molang through `ctx`.
    /// Expressions that fail compile to 0 and are recorded in `ctx.bad`.
    pub fn parse(
        bytes: &[u8],
        skeleton: &Skeleton,
        ctx: &mut CompileCtx<'_>,
    ) -> Result<Self, AnimationError> {
        let json: Json = serde_json::from_slice(bytes)?;
        let animations = json
            .get("animations")
            .and_then(Json::as_object)
            .ok_or(AnimationError::NoAnimations)?;
        let mut reader = Reader { ctx, skeleton };
        Ok(Self(
            animations
                .iter()
                .map(|(name, body)| {
                    (name.clone(), Arc::new(reader.animation(name, body)))
                })
                .collect::<HashMap<_, _>>(),
        ))
    }
}

/// Where in a file an expression sits, for the report should it fail to compile.
struct Place<'p> {
    /// The animation.
    animation: &'p str,
    /// The bone, or `timeline`.
    target: &'p str,
    /// The channel; empty on the timeline.
    channel: &'p str,
}

/// Reads one file's animations against a skeleton.
struct Reader<'c, 'a> {
    /// Where programs and problems go.
    ctx: &'c mut CompileCtx<'a>,
    /// The bones animations may address.
    skeleton: &'c Skeleton,
}

impl Reader<'_, '_> {
    /// One animation.
    fn animation(&mut self, name: &str, body: &Json) -> Animation {
        let mode = match body.get("loop") {
            Some(Json::Bool(true)) => LoopMode::Loop,
            Some(Json::String(mode)) if mode == "true" || mode == "loop" => {
                LoopMode::Loop
            },
            Some(Json::String(mode)) if mode == "hold_on_last_frame" => {
                LoopMode::Hold
            },
            _ => LoopMode::Once,
        };
        let mut tracks = Vec::new();
        let mut last_key = 0f32;
        for (bone_name, channels) in body
            .get("bones")
            .and_then(Json::as_object)
            .into_iter()
            .flatten()
        {
            let Some(bone) = self.skeleton.find(bone_name) else {
                continue;
            };
            let channel = |reader: &mut Self, key: &str, property| {
                let place = Place {
                    animation: name,
                    target: bone_name,
                    channel: key,
                };
                channels
                    .get(key)
                    .map(|value| reader.channel(property, value, &place))
            };
            let track = BoneTrack::builder()
                .bone(bone)
                .rotation(channel(self, "rotation", Property::Rotation))
                .position(channel(self, "position", Property::Position))
                .scale(channel(self, "scale", Property::Scale))
                .build();
            for channel in [&track.rotation, &track.position, &track.scale]
                .into_iter()
                .flatten()
            {
                if let Some(key) = channel.keys.last() {
                    last_key = last_key.max(key.time);
                }
            }
            tracks.push(track);
        }
        let length = match body.get("animation_length").and_then(Json::as_f64) {
            Some(length) if length > 0. => length as f32,
            // Without a length, an animation lasts until its last bone key, or forever.
            _ if last_key > 0. => last_key,
            _ => f32::INFINITY,
        };
        let mut timeline = self.timeline(name, body.get("timeline"));
        for (time, effects) in body
            .get("sound_effects")
            .and_then(Json::as_object)
            .into_iter()
            .flatten()
        {
            if let Ok(time) = time.parse::<f32>()
                && time.is_finite()
                && time >= 0.
            {
                timeline.extend(
                    Program::effects(Some(effects))
                        .map(|program| (time, Arc::new(program))),
                );
            }
        }
        timeline.sort_by(|a, b| a.0.total_cmp(&b.0));
        let weight_place = Place {
            animation: name,
            target: "blend_weight",
            channel: "",
        };
        let blend_weight = body
            .get("blend_weight")
            .map(|weight| self.scalar(weight, &weight_place, 0.));
        Animation::builder()
            .length(length)
            .mode(mode)
            .tracks(tracks)
            .timeline(timeline)
            .blend_weight(blend_weight)
            .build()
    }

    /// A channel: one bare value, one keyframe object, or keyframes by time.
    fn channel(
        &mut self,
        property: Property,
        value: &Json,
        place: &Place<'_>,
    ) -> Channel {
        let keyed = value
            .as_object()
            .filter(|map| map.keys().any(|key| key.parse::<f32>().is_ok()));
        let mut keys = match keyed {
            Some(map) => map
                .iter()
                .filter_map(|(time, value)| {
                    let time = time.parse::<f32>().ok()?;
                    Some(self.keyframe(time, value, place))
                })
                .collect(),
            None => vec![self.keyframe(0., value, place)],
        };
        keys.sort_by(|a: &Keyframe, b| a.time.total_cmp(&b.time));
        Channel { property, keys }
    }

    /// A keyframe: a value, or an object with `pre`, `post`, `vector` and `lerp_mode`.
    fn keyframe(
        &mut self,
        time: f32,
        value: &Json,
        place: &Place<'_>,
    ) -> Keyframe {
        // One keyframe has these fields; keyframes by time have times instead.
        let key_fields = ["pre", "post", "vector", "lerp_mode"];
        let Some(object) = value
            .as_object()
            .filter(|o| key_fields.iter().any(|key| o.contains_key(*key)))
        else {
            let vector = self.vector(value, place, time);
            return Keyframe::builder()
                .time(time)
                .pre(vector.clone())
                .post(vector)
                .catmull(false)
                .build();
        };
        let side = |key: &str| object.get(key).or_else(|| object.get("vector"));
        let pre_json = side("pre").or_else(|| object.get("post"));
        let post_json = side("post").or_else(|| object.get("pre"));
        let zero = || [0., 0., 0.].map(Scalar::Const);
        let pre = pre_json.map_or_else(zero, |v| self.vector(v, place, time));
        let post = post_json.map_or_else(zero, |v| self.vector(v, place, time));
        Keyframe::builder()
            .time(time)
            .pre(pre)
            .post(post)
            .catmull(
                object.get("lerp_mode").and_then(Json::as_str)
                    == Some("catmullrom"),
            )
            .build()
    }

    /// Three axes from a number, a string, or an array of one or three of either, for the
    /// key at `time`.
    fn vector(
        &mut self,
        value: &Json,
        place: &Place<'_>,
        time: f32,
    ) -> [Scalar; 3] {
        match value {
            Json::Array(items) if items.len() == 1 => {
                let axis = items
                    .first()
                    .map_or(Scalar::Const(0.), |v| self.scalar(v, place, time));
                [axis.clone(), axis.clone(), axis]
            },
            Json::Array(items) => [0, 1, 2].map(|i| {
                items
                    .get(i)
                    .map_or(Scalar::Const(0.), |v| self.scalar(v, place, time))
            }),
            single => {
                let axis = self.scalar(single, place, time);
                [axis.clone(), axis.clone(), axis]
            },
        }
    }

    /// One axis: a number, or Molang compiled now; bad Molang reads 0 and is recorded.
    fn scalar(&mut self, value: &Json, place: &Place<'_>, time: f32) -> Scalar {
        match value {
            Json::Number(n) => Scalar::Const(n.as_f64().unwrap_or(0.) as f32),
            Json::String(src) => self.compile(src, place, time).map_or(
                Scalar::Const(0.),
                |program| match program.constant() {
                    Some(n) => Scalar::Const(n),
                    None => Scalar::Expr(Arc::new(program)),
                },
            ),
            _ => Scalar::Const(0.),
        }
    }

    /// Compiles `src`, recording a failure at `place` and `time`.
    fn compile(
        &mut self,
        src: &str,
        place: &Place<'_>,
        time: f32,
    ) -> Option<Program> {
        match Program::compile_for(
            src,
            self.ctx.layout,
            self.ctx.unknown,
            Some(self.skeleton),
        ) {
            Ok(program) => Some(program),
            Err(error) => {
                // Formatted only here: nearly every expression compiles.
                let Place {
                    animation,
                    target,
                    channel,
                } = place;
                self.ctx.bad.push(super::BadExpression {
                    location: format!(
                        "{} {animation} {target} {channel} {time}",
                        self.ctx.file
                    ),
                    error,
                });
                None
            },
        }
    }

    /// The timeline: programs by time, merged per key when the model asks.
    fn timeline(
        &mut self,
        name: &str,
        value: Option<&Json>,
    ) -> Vec<(f32, Arc<Program>)> {
        let mut timeline = Vec::new();
        for (time, lines) in
            value.and_then(Json::as_object).into_iter().flatten()
        {
            let Ok(time) = time.parse::<f32>() else {
                continue;
            };
            let lines: Vec<&str> = match lines {
                Json::String(line) => vec![line.as_str()],
                Json::Array(lines) => {
                    lines.iter().filter_map(Json::as_str).collect()
                },
                _ => Vec::new(),
            };
            let place = Place {
                animation: name,
                target: "timeline",
                channel: "",
            };
            let sources = if self.ctx.merge_multiline {
                vec![lines.join("\n")]
            } else {
                lines.into_iter().map(str::to_owned).collect()
            };
            for src in sources {
                if let Some(program) = self.compile(&src, &place, time) {
                    timeline.push((time, Arc::new(program)));
                }
            }
        }
        timeline
    }
}
