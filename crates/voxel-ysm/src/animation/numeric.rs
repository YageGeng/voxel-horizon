//! A script-free subset for bundled skeletal motion. The player loader remains permissive.

use super::{AnimationSet, CompileCtx, LoopMode};
use crate::{geometry::Skeleton, pose::Pose};
use serde_json::Value;

/// Keep the validated tracks private so numeric sampling can never run an expression.
pub struct NumericClips {
    clips: AnimationSet,
    bones: usize,
}

impl NumericClips {
    /// Check names and source channels before normal parsing can silently ignore a bad bone.
    pub fn parse(bytes: &[u8], skeleton: &Skeleton) -> Result<Self, String> {
        let file: Value =
            serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
        if file.get("format_version").and_then(Value::as_str) != Some("1.8.0") {
            return Err("expected animation format 1.8.0".into());
        }
        let entries = file
            .get("animations")
            .and_then(Value::as_object)
            .ok_or("missing animations")?;
        // The strict wildlife loader cannot treat a motionless asset as a usable clip bank.
        if entries.is_empty() {
            return Err("empty animation bank".into());
        }
        for (name, clip) in entries {
            let object = clip.as_object().ok_or("invalid animation")?;
            let length = clip
                .get("animation_length")
                .and_then(Value::as_f64)
                .ok_or("missing duration")?;
            if length <= 0.
                || !(length as f32).is_finite()
                || !clip.get("loop").is_some_and(Value::is_boolean)
                || object.keys().any(|key| {
                    !matches!(
                        key.as_str(),
                        "bones" | "loop" | "animation_length"
                    )
                })
            {
                return Err(format!("invalid numeric clip {name}"));
            }
            let bones = clip
                .get("bones")
                .and_then(Value::as_object)
                .ok_or("missing bone tracks")?;
            if bones.is_empty() {
                return Err(format!("empty clip {name}"));
            }
            for (bone, track) in bones {
                if !skeleton.bones.iter().any(|b| b.name == *bone)
                    || bone == "root"
                {
                    return Err(format!(
                        "invalid animated bone {bone} in {name}"
                    ));
                }
                let channels = track.as_object().ok_or("invalid track")?;
                // A valid bone name alone does not yield any numeric motion to sample.
                if channels.is_empty() {
                    return Err(format!("empty track {name}.{bone}"));
                }
                for (channel, keys) in channels {
                    if !matches!(channel.as_str(), "position" | "rotation") {
                        return Err(format!("invalid {bone}.{channel}"));
                    }
                    let mut first = false;
                    let mut last = false;
                    for (at, values) in
                        keys.as_object().ok_or("expected numeric keyframes")?
                    {
                        let t = at
                            .parse::<f64>()
                            .map_err(|error| error.to_string())?;
                        let vector = values
                            .as_array()
                            .ok_or("expected numeric vector")?;
                        if !(0. ..=length).contains(&t)
                            || vector.len() != 3
                            || !vector.iter().all(|v| {
                                v.as_f64()
                                    .is_some_and(|n| (n as f32).is_finite())
                            })
                        {
                            return Err(format!(
                                "invalid {name}.{bone}.{channel} at {at}"
                            ));
                        }
                        first |= t.abs() < f64::EPSILON;
                        last |= (t - length).abs() < f64::EPSILON;
                    }
                    if !first || !last {
                        return Err(format!(
                            "incomplete keys in {name}.{bone}.{channel}"
                        ));
                    }
                }
            }
        }
        let clips = AnimationSet::parse(
            bytes,
            skeleton,
            &mut CompileCtx::builder()
                .layout(&mut Default::default())
                .unknown(&mut Default::default())
                .bad(&mut Vec::new())
                .merge_multiline(false)
                .file("motion.animation.json")
                .build(),
        )
        .map_err(|error| error.to_string())?;
        Ok(Self {
            clips,
            bones: skeleton.bones.len(),
        })
    }

    /// Return the duration and authored loop mode without exposing mutable animation tracks.
    pub fn timing(&self, name: &str) -> Option<(f32, LoopMode)> {
        self.clips.get(name).map(|clip| (clip.length, clip.mode))
    }

    /// Sample seconds into a reusable local pose. Missing clips explicitly restore rest.
    pub fn sample(&self, name: &str, seconds: f32, pose: &mut Pose) {
        pose.reset(self.bones);
        let Some(clip) = self.clips.get(name) else {
            return;
        };
        let t = clip.mode.local_time(clip.length, seconds.max(0.));
        for track in &clip.tracks {
            let Some(offset) = pose.0.get_mut(usize::from(track.bone)) else {
                continue;
            };
            if let Some(position) = &track.position {
                offset.position = position.numeric(t);
            }
            if let Some(rotation) = &track.rotation {
                offset.rotation = rotation.numeric(t);
            }
        }
    }
}
