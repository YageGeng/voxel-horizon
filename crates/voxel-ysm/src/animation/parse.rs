//! Resolves a typed Bedrock animation file against a skeleton and compiles its Molang.

use std::sync::Arc;

use super::file::{
    AnimationDef, AnimationFile, Axis, ChannelDef, ChannelObject,
    Interpolation, Key, KeyFields, Vector,
};
use super::{
    Animation, AnimationError, AnimationSet, BoneTrack, Channel, CompileCtx,
    Keyframe, Property, Scalar,
};
use crate::bedrock::{Entry, Object, OneOrMany, TimeMap};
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
        let Object(file) =
            serde_json::from_slice::<Object<AnimationFile>>(bytes)?;
        let animations = file.animations.ok_or(AnimationError::NoAnimations)?;
        let mut reader = Reader { ctx, skeleton };
        Ok(Self(
            animations
                .into_iter()
                .map(|(name, Object(body))| {
                    let animation = reader.animation(&name, body);
                    (name, Arc::new(animation))
                })
                .collect(),
        ))
    }
}

/// Location in an animation file used for expression diagnostics.
struct Place<'p> {
    animation: &'p str,
    target: &'p str,
    channel: &'p str,
}

/// Reads one file's animations against a skeleton.
struct Reader<'c, 'a> {
    ctx: &'c mut CompileCtx<'a>,
    skeleton: &'c Skeleton,
}

impl Reader<'_, '_> {
    /// Resolves authored bone names and derives a missing length from the last bone key.
    fn animation(&mut self, name: &str, body: AnimationDef) -> Animation {
        let mut tracks = Vec::new();
        let mut last_key = 0f32;
        for (bone_name, Object(channels)) in body.bones {
            let Some(bone) = self.skeleton.find(&bone_name) else {
                continue;
            };
            let mut channel = |value: Option<ChannelDef>, property, key| {
                let place = Place {
                    animation: name,
                    target: &bone_name,
                    channel: key,
                };
                value.map(|value| {
                    let channel = self.channel(property, value, &place);
                    if let Some(key) = channel.keys.last() {
                        last_key = last_key.max(key.time);
                    }
                    channel
                })
            };
            tracks.push(
                BoneTrack::builder()
                    .bone(bone)
                    .rotation(channel(
                        channels.rotation,
                        Property::Rotation,
                        "rotation",
                    ))
                    .position(channel(
                        channels.position,
                        Property::Position,
                        "position",
                    ))
                    .scale(channel(channels.scale, Property::Scale, "scale"))
                    .build(),
            );
        }
        let length = if body.animation_length > 0. {
            body.animation_length
        } else if last_key > 0. {
            last_key
        } else {
            f32::INFINITY
        };
        let mut timeline = self.timeline(name, body.timeline);
        for (time, effects) in body.sound_effects.entries.into_values() {
            if time >= 0. {
                timeline.extend(
                    effects.programs().map(|program| (time, Arc::new(program))),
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
            .blend_weight
            .as_ref()
            .map(|axis| self.scalar(axis, &weight_place, 0.));
        Animation::builder()
            .length(length)
            .mode(body.loop_mode)
            .tracks(tracks)
            .timeline(timeline)
            .blend_weight(blend_weight)
            .build()
    }

    /// Resolves a constant channel or its timestamped keys in ascending playback order.
    fn channel(
        &mut self,
        property: Property,
        value: ChannelDef,
        place: &Place<'_>,
    ) -> Channel {
        let keys = match value {
            ChannelDef::Vector(vector) => {
                vec![self.keyframe(0., &Key::Vector(vector), place)]
            },
            ChannelDef::Object(ChannelObject::Single(fields)) => {
                vec![self.keyframe(0., &Key::Object(fields), place)]
            },
            ChannelDef::Object(ChannelObject::Timed(timed)) => {
                let mut keys: Vec<_> = timed
                    .entries
                    .into_values()
                    .map(|(time, key)| self.keyframe(time, &key, place))
                    .collect();
                keys.sort_by(|a, b| a.time.total_cmp(&b.time));
                keys
            },
        };
        Channel { property, keys }
    }

    /// Compiles a key's pre/post values, using the opposite side only after the shared vector.
    fn keyframe(
        &mut self,
        time: f32,
        key: &Key,
        place: &Place<'_>,
    ) -> Keyframe {
        let (pre, post, catmull) = match key {
            Key::Vector(vector) => {
                let value = self.vector(vector, place, time);
                (value.clone(), value, false)
            },
            Key::Object(fields) => {
                let KeyFields {
                    pre,
                    post,
                    vector,
                    lerp_mode,
                } = fields.as_ref();
                // Two distinct authored sides compile independently. A lone source supplies
                // both sides of the key and shares its compiled programs and diagnostics.
                let (before, after) = match (pre, post, vector) {
                    (Some(left), Some(right), _)
                    | (Some(left), None, Some(right))
                    | (None, Some(right), Some(left)) => (
                        self.vector(left, place, time),
                        self.vector(right, place, time),
                    ),
                    _ => {
                        let source =
                            pre.as_ref().or(post.as_ref()).or(vector.as_ref());
                        let value = source.map_or_else(
                            || [0., 0., 0.].map(Scalar::Const),
                            |value| self.vector(value, place, time),
                        );
                        (value.clone(), value)
                    },
                };
                (before, after, *lerp_mode == Interpolation::CatmullRom)
            },
        };
        Keyframe::builder()
            .time(time)
            .pre(pre)
            .post(post)
            .catmull(catmull)
            .build()
    }

    /// One scalar or a singleton array broadcasts; other arrays supply axes independently.
    fn vector(
        &mut self,
        vector: &Vector,
        place: &Place<'_>,
        time: f32,
    ) -> [Scalar; 3] {
        let axis = match vector {
            Vector::Uniform(axis) => self.scalar(axis, place, time),
            Vector::Axes(axes) => {
                return axes
                    .each_ref()
                    .map(|axis| self.scalar(axis, place, time));
            },
        };
        [axis.clone(), axis.clone(), axis]
    }

    /// Stores literal numbers directly and compiles authored Molang once at load time.
    fn scalar(&mut self, value: &Axis, place: &Place<'_>, time: f32) -> Scalar {
        match value {
            Axis::Number(number) => Scalar::Const(*number),
            Axis::Invalid(_) => Scalar::Const(0.),
            Axis::Expression(src) => self.compile(src, place, time).map_or(
                Scalar::Const(0.),
                |program| match program.constant() {
                    Some(n) => Scalar::Const(n),
                    None => Scalar::Expr(Arc::new(program)),
                },
            ),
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

    /// Compiles timeline lines in authored order, optionally merging lines at the same key.
    fn timeline(
        &mut self,
        name: &str,
        keys: TimeMap<OneOrMany<Entry<String>>>,
    ) -> Vec<(f32, Arc<Program>)> {
        let mut timeline = Vec::new();
        let place = Place {
            animation: name,
            target: "timeline",
            channel: "",
        };
        let merge_multiline = self.ctx.merge_multiline;
        for (time, lines) in keys.entries.into_values() {
            let lines = lines
                .as_ref()
                .iter()
                .filter_map(Entry::as_option)
                .map(String::as_str);
            let mut compile = |source: &str| {
                if let Some(program) = self.compile(source, &place, time) {
                    timeline.push((time, Arc::new(program)));
                }
            };
            if merge_multiline {
                compile(&lines.collect::<Vec<_>>().join("\n"));
            } else {
                lines.for_each(compile);
            }
        }
        timeline
    }
}
