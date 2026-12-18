//! Intersect only coplanar, equally oriented triangles. Share split points in the
//! common plane, then recover each surface's attributes in its original triangle.

use super::super::{
    landmarks::LandmarkPanels,
    mesh::{CANOPY, Geometry},
};
use super::{Batch, CROWN_DROP, ProxyBatches, SourceKind, Sources};
use bevy::{
    math::{DVec2, DVec3},
    mesh::{
        Indices, VertexAttributeValues, octahedral_decode_signed,
        octahedral_encode_signed,
    },
    platform::collections::{HashMap, HashSet},
    prelude::*,
    shape::{Aabb3d, IntersectsVolume},
};
use std::borrow::Cow;
use typed_builder::TypedBuilder;

/// A right-handed projection of a plane. Dropping its largest normal component
/// keeps signed areas well conditioned, including on a sloped crown band.
#[derive(Clone, Copy, PartialEq)]
struct Projection(usize, usize);

impl From<DVec3> for Projection {
    /// Use the same axes for every triangle with the same oriented normal.
    fn from(normal: DVec3) -> Self {
        let axis = normal.abs().max_position();
        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
        if normal[axis] > 0. {
            Self(u, v)
        } else {
            Self(v, u)
        }
    }
}

impl Projection {
    /// Keep world coordinates in double precision until writing the tile-local mesh.
    fn project(self, point: DVec3) -> DVec2 {
        DVec2::new(point[self.0], point[self.1])
    }
}

/// The two in-plane parts of the shader transform, in their actual evaluation order.
#[derive(Clone, Copy, PartialEq)]
struct Frame {
    origin: Vec2,
    drop: Vec2,
    // Patch::emit infers the default displacement from a rounded source corner.
    // It can differ from origin - drop on vertical contacts.
    corner_shift: DVec2,
}

impl Frame {
    /// Round once on the coarsest participating local grid, independently on each axis.
    /// Check the shader's f32 addition as well: a fractional translation can put the
    /// nearest grid point on a tie, while an adjacent point agrees in every frame.
    fn common(point: DVec2, frames: &[Self]) -> DVec2 {
        let mut result = point;
        for axis in [0, 1] {
            let shift =
                |f: &Self| f64::from(f.origin[axis]) - f64::from(f.drop[axis]);
            let coarse = frames
                .iter()
                .max_by(|a, b| {
                    (point[axis] - shift(a))
                        .abs()
                        .total_cmp(&(point[axis] - shift(b)).abs())
                        .then_with(|| shift(a).total_cmp(&shift(b)))
                })
                .expect("shared point");
            let local = (point[axis] - shift(coarse)) as f32;
            let world = |v: f32, f: &Self| {
                (v + f.origin[axis] - f.drop[axis] + 0.).to_bits()
            };
            if let Some(value) = [local, local.next_down(), local.next_up()]
                .into_iter()
                .filter_map(|v| {
                    let w = shift(coarse) + f64::from(v);
                    frames
                        .iter()
                        .all(|f| {
                            world((w - shift(f)) as f32, f) == world(v, coarse)
                        })
                        .then_some(w)
                })
                .min_by(|a, b| {
                    (a - point[axis]).abs().total_cmp(&(b - point[axis]).abs())
                })
            {
                result[axis] = value;
            }
        }
        result
    }

    /// Convert the common position back to this draw's coordinates before interpolation.
    fn local(self, point: DVec2) -> Vec2 {
        (point - self.origin.as_dvec2() + self.drop.as_dvec2()).as_vec2()
    }
}

/// Keep both sides in the same plane coordinates, even across different batch origins.
#[derive(Clone, TypedBuilder)]
pub(super) struct Cut {
    pub(super) owner: Entity,
    triangle: usize,
    source: [DVec3; 3],
    mask: [DVec2; 3],
}

impl Cut {
    /// Split off each outside half-plane. Only the polygon inside all three edges is omitted.
    fn subtract(&self, mut polygon: Vec<DVec2>, output: &mut Vec<Vec<DVec2>>) {
        let [a, b, c] = self.mask;
        // Earlier masks can leave disjoint pieces. Do not extend a later cell's
        // boundary through them, which would create unnecessary edges and vertices.
        let edges = [(a, b), (b, c), (c, a)];
        if edges.iter().any(|&(p, q)| {
            polygon.iter().all(|&v| (q - p).perp_dot(v - p) <= 0.)
        }) {
            output.push(polygon);
            return;
        }
        for (start, end) in edges {
            let Some(mut last) = polygon.last().copied() else {
                break;
            };
            let distance = |p| (end - start).perp_dot(p - start);
            let mut from = distance(last);
            let mut inside = Vec::new();
            let mut outside = Vec::new();
            for point in polygon {
                let to = distance(point);
                if (from < 0. && to > 0.) || (from > 0. && to < 0.) {
                    // Preserve an exact corner on the crossed segment. Lerp can leave
                    // distinct coordinates on either side of zero.
                    let delta = point - last;
                    let edge = if delta.perp_dot(start - last) == 0. {
                        start
                    } else if delta.perp_dot(end - last) == 0. {
                        end
                    } else {
                        // Keep constant coordinates exact on either axis-aligned line.
                        DVec2::select(
                            start.cmpeq(end),
                            start,
                            last + delta * (from / (from - to)),
                        )
                    };
                    inside.push(edge);
                    outside.push(edge);
                }
                if to >= 0. {
                    inside.push(point);
                }
                if to <= 0. {
                    outside.push(point);
                }
                last = point;
                from = to;
            }
            if outside.len() >= 3 {
                output.push(outside);
            }
            polygon = inside;
        }
    }
}

/// Identify a breakpoint before f32 rounding bends a straight edge. The tolerance
/// covers only f64 intersection roundoff and never enters the plane or area tests.
fn on_segment(p: DVec2, start: DVec2, end: DVec2) -> bool {
    if (p - start).dot(p - end) >= 0. {
        return false;
    }
    let scale = p
        .abs()
        .max(start.abs())
        .max(end.abs())
        .max_element()
        .max(1.);
    let direction = end - start;
    direction.perp_dot(p - start).abs()
        <= 16. * f64::EPSILON * scale * direction.abs().max_element()
}

/// A plane's sorted shared endpoints, with a lookup for intersections computed two ways.
struct Breakpoints {
    points: Vec<DVec2>,
    aliases: HashMap<[u64; 2], DVec2>,
}

impl Breakpoints {
    /// Fold signed zero consistently in both the input-corner set and the alias map.
    fn key(point: DVec2) -> [u64; 2] {
        point.to_array().map(|x| (x + 0.).to_bits())
    }

    /// Resolve f64 roundoff before a split lands on opposite sides of an f32 midpoint.
    /// Never merge two distinct original corners, even on an extremely thin face.
    fn new(mut points: Vec<DVec2>, originals: &HashSet<[u64; 2]>) -> Self {
        points.sort_unstable_by(|a, b| {
            a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y))
        });
        points.dedup();
        let mut aliases = HashMap::default();
        for &p in &points {
            if originals.contains(&Self::key(p)) {
                continue;
            }
            let tolerance = 16. * f64::EPSILON * p.abs().max_element().max(1.);
            let first = points.partition_point(|q| q.x < p.x - tolerance);
            // Prefer an exact source corner, then the first point in plane order.
            let nearby = points
                .iter()
                .skip(first)
                .take_while(|q| q.x <= p.x + tolerance)
                .filter(|q| (q.y - p.y).abs() <= tolerance);
            if let Some(&q) =
                nearby.min_by_key(|&&q| !originals.contains(&Self::key(q)))
                && q != p
            {
                // A chain of near-identical intersections must have a single survivor.
                let canonical =
                    aliases.get(&Self::key(q)).copied().unwrap_or(q);
                aliases.insert(Self::key(p), canonical);
            }
        }
        points.retain(|&p| !aliases.contains_key(&Self::key(p)));
        Self { points, aliases }
    }
}

/// Only triangles that change need a replacement in the original index stream.
pub(super) type Patches = HashMap<usize, Patch>;

/// The visible polygons for a single original triangle, before or after stitching its edges.
#[derive(Clone, PartialEq, TypedBuilder)]
pub(super) struct Patch {
    projection: Projection,
    source: [DVec3; 3],
    pieces: Vec<Vec<DVec2>>,
    // Keep raw intersections for collinearity tests even when emission needs a shared grid.
    #[builder(default)]
    aligned: HashMap<[u64; 2], Vec2>,
}

impl Patch {
    /// Start with the full source so uncut neighbors can also accept a new edge vertex.
    fn new(vertices: [DVec3; 3], normal: DVec3) -> Self {
        let projection = Projection::from(normal);
        let source = vertices.map(|p| projection.project(p));
        Self::builder()
            .projection(projection)
            .source(vertices)
            .pieces(vec![source.to_vec()])
            .build()
    }

    /// Subtract only the new masks from the cached local coverage, in deterministic order.
    fn overlay(local: &Patches, cuts: &mut [Cut]) -> Patches {
        let mut patches = Patches::default();
        cuts.sort_unstable_by_key(|c| {
            (c.triangle, c.mask.map(|p| p.to_array().map(f64::to_bits)))
        });
        for group in cuts.chunk_by(|a, b| a.triangle == b.triangle) {
            let first = group.first().expect("nonempty group");
            let mut patch =
                local.get(&first.triangle).cloned().unwrap_or_else(|| {
                    let (_, normal) = Face::plane(first.source)
                        .expect("nondegenerate source");
                    Self::new(first.source, normal)
                });
            for cut in group {
                let mut visible = Vec::new();
                for piece in patch.pieces {
                    cut.subtract(piece, &mut visible);
                }
                patch.pieces = visible;
            }
            patches.insert(first.triangle, patch);
        }
        patches
    }

    /// Insert every open-segment breakpoint in edge order, including the original diagonal.
    fn stitch(&mut self, shared: &Breakpoints) -> bool {
        let points = &shared.points;
        let mut changed = false;
        let mut splits = Vec::new();
        for piece in &mut self.pieces {
            // The rounded mesh and the open-segment search must see the same corners.
            for point in piece.iter_mut() {
                let key = Breakpoints::key(*point);
                if let Some(&corner) = shared.aliases.get(&key) {
                    *point = corner;
                    changed = true;
                }
            }
            let mut ring = Vec::new();
            let Some(mut start) = piece.last().copied() else {
                continue;
            };
            for &end in piece.iter() {
                let direction = end - start;
                // The input is sorted by the first projected coordinate. Reject disjoint
                // spans before evaluating the more expensive collinearity predicate.
                let left = points.partition_point(|p| p.x < start.x.min(end.x));
                let right =
                    points.partition_point(|p| p.x <= start.x.max(end.x));
                for &p in
                    points.get(left..right).expect("sorted plane interval")
                {
                    if on_segment(p, start, end) {
                        splits.push((direction.dot(p - start), p));
                    }
                }
                if !splits.is_empty() {
                    changed = true;
                    splits.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
                    ring.extend(splits.drain(..).map(|(_, p)| p));
                }
                ring.push(end);
                start = end;
            }
            *piece = ring;
        }
        changed
    }

    /// Interpolate surface attributes from the original triangle, but write the shared
    /// projected coordinates directly so that separate interpolation paths cannot drift.
    fn emit(&self, indices: [usize; 3], mesh: &mut Mesh, next: &mut Vec<u32>) {
        let VertexAttributeValues::Float32x3(positions) = mesh
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .expect("proxy positions")
        else {
            unreachable!()
        };
        let corners = indices.map(|i| {
            Vec3::from_array(*positions.get(i).expect("proxy corner"))
                .as_dvec3()
        });
        let [a, b, c] = corners.map(|p| self.projection.project(p));
        let shift = self.projection.project(self.source[0]) - a;
        let area = (b - a).perp_dot(c - a);
        for polygon in &self.pieces {
            let mut ring = Vec::with_capacity(polygon.len());
            for &point in polygon {
                // Evaluate attributes at the actual f32 endpoint. The same intersection
                // can arrive by different clipping paths, particularly near a UV of zero.
                let local = self
                    .aligned
                    .get(&Breakpoints::key(point))
                    .copied()
                    .unwrap_or_else(|| (point - shift).as_vec2())
                    .as_dvec2();
                let uv = DVec2::new(
                    (local - a).perp_dot(c - a),
                    (b - a).perp_dot(local - a),
                ) / area;
                let [origin, u, v] = corners;
                let mut position =
                    origin + (u - origin) * uv.x + (v - origin) * uv.y;
                position[self.projection.0] = local.x;
                position[self.projection.1] = local.y;
                ring.push((
                    point,
                    Intersection {
                        indices,
                        point: uv,
                        position: position.as_vec3(),
                    },
                ));
            }
            // Intersections on a corner can coincide only after conversion back to f32.
            ring.dedup_by_key(|(_, p)| p.position);
            if ring.len() > 1
                && ring.first().map(|(_, p)| p.position)
                    == ring.last().map(|(_, p)| p.position)
            {
                ring.pop();
            }
            if ring.len() < 3 {
                continue;
            }
            let mut vertices = Vec::with_capacity(ring.len());
            for (raw, vertex) in ring {
                let p = self.projection.project(vertex.position.as_dvec3());
                // Keep packed normals and texture coordinates bit-exact at original corners.
                let index = if let Some(i) =
                    corners.iter().position(|&v| v.as_vec3() == vertex.position)
                {
                    *indices.get(i).expect("source corner") as u32
                } else {
                    let index = mesh.count_vertices() as u32;
                    vertex.append(mesh);
                    index
                };
                vertices.push((raw, p, index));
            }
            triangulate(vertices, next);
        }
    }
}

/// Triangulate a rounded ring without ever skipping a collinear boundary vertex.
fn triangulate(mut vertices: Vec<(DVec2, DVec2, u32)>, next: &mut Vec<u32>) {
    // Peel convex ears instead of drawing a fan: a fan can silently reconnect
    // the endpoints of a split edge by dropping its flat first or last triangle.
    while vertices.len() >= 3 {
        let n = vertices.len();
        let mut found = false;
        for i in 0..n {
            let [(start, a, ia), (middle, b, ib), (end, c, ic)] =
                [i, (i + 1) % n, (i + 2) % n]
                    .map(|k| *vertices.get(k).expect("cyclic vertex"));
            // Check the stored coordinates both exactly (widened) and with the native
            // f32 determinant. Try the next ear or cyclic order if subtraction cancels.
            let [x, y, z] = [a, b, c].map(|p| p.as_vec2());
            if (b - a).perp_dot(c - a) <= 0. || (y - x).perp_dot(z - x) <= 0. {
                continue;
            }
            // Never peel a straight chain as a sliver, or leave it as the last ear
            // after quantization. Both operations would undo a shared edge split.
            if n > 3 && on_segment(middle, start, end) {
                continue;
            }
            if vertices.iter().any(|&(raw, p, id)| {
                ![ia, ib, ic].contains(&id)
                    && (on_segment(raw, start, end)
                        || ((b - a).perp_dot(p - a) >= 0.
                            && (c - b).perp_dot(p - b) >= 0.
                            && (a - c).perp_dot(p - c) >= 0.))
            }) {
                continue;
            }
            next.extend([ia, ib, ic]);
            vertices.remove((i + 1) % n);
            found = true;
            break;
        }
        if !found {
            break;
        }
    }
}

/// A new vertex keeps the same barycentric coordinates in every attribute stream.
struct Intersection {
    indices: [usize; 3],
    point: DVec2,
    position: Vec3,
}

impl Intersection {
    /// Interpolate in double precision and round only the final vertex back to the mesh format.
    fn interpolate<const N: usize, T: Copy + Into<f64>>(
        &self,
        values: &[[T; N]],
    ) -> [f32; N] {
        let [a, b, c] =
            self.indices.map(|i| *values.get(i).expect("proxy vertex"));
        let mut result = a.map(Into::into);
        for ((x, y), z) in result.iter_mut().zip(b).zip(c) {
            *x = *x
                + self.point.x * (y.into() - *x)
                + self.point.y * (z.into() - *x);
        }
        result.map(|x| x as f32)
    }

    /// Decode packed normals before interpolation so a cut never crosses the octahedral seam.
    fn append(&self, mesh: &mut Mesh) {
        use VertexAttributeValues::*;
        // Position is shared across the seam. Shading still belongs to this source.
        for (key, attribute) in mesh.attributes_mut() {
            match attribute {
                Float32x2(v) => v.push(self.interpolate(v)),
                Float32x3(v) if key.id == Mesh::ATTRIBUTE_POSITION.id => {
                    v.push(self.position.to_array())
                },
                Float32x3(v) => v.push(self.interpolate(v)),
                Float32x4(v) => v.push(self.interpolate(v)),
                // A cut touches very few colors. Leave the rest of the tile packed,
                // using the same f32-to-f16 rounding as the original mesh upload.
                Float16x4(v) => {
                    v.push(self.interpolate(v).map(half::f16::from_f32))
                },
                Snorm16x2(v) => {
                    let [a, b, c] = self.indices.map(|i| {
                        let xy = v
                            .get(i)
                            .expect("proxy normal")
                            .map(|x| f32::from(x) / 32767.);
                        octahedral_decode_signed(Vec2::from_array(xy))
                    });
                    let uv = self.point.as_vec2();
                    let normal = octahedral_encode_signed(
                        a + (b - a) * uv.x + (c - a) * uv.y,
                    );
                    v.push(
                        normal.to_array().map(|x| (x * 32767.).round() as i16),
                    );
                },
                _ => unreachable!("unexpected horizon vertex format"),
            }
        }
    }
}

/// A triangle in the common world frame, used only while installing a batch.
#[derive(TypedBuilder)]
struct Face {
    entity: Entity,
    triangle: usize,
    vertices: [DVec3; 3],
    frame: Frame,
    // Keep all corner attributes because a crown can change colors and normals across a band.
    appearance: [([u32; 4], [u32; 3]); 3],
    normal: DVec3,
    // Project away the dominant normal axis for a non-degenerate two-dimensional sweep.
    bounds: [DVec2; 2],
}

impl Face {
    /// Translate only after widening the horizontal axes, keeping distinct sub-block planes
    /// separate even when the tile origin is large. Y matches the shader's crown displacement.
    fn world(p: Vec3, origin: Vec3, drop: f32) -> DVec3 {
        DVec3::new(
            f64::from(p.x) + f64::from(origin.x),
            f64::from(p.y + origin.y - drop),
            f64::from(p.z) + f64::from(origin.z),
        )
    }

    /// Remove the horizontal edge length before forming the plane of a tapered crown band.
    fn plane([a, b, c]: [DVec3; 3]) -> Option<([u32; 4], DVec3)> {
        let (ab, ac) = (b - a, c - a);
        let mut n = ab.cross(ac);
        if n == DVec3::ZERO {
            return None;
        }
        // The two triangles can have different base widths. Use a unit horizontal edge
        // so that neither the plane nor its exact point test depends on that width.
        if n.x == 0. && n.z == 0. {
            n = DVec3::Y * n.y.signum();
        } else if n.x == 0. || n.z == 0. {
            let axis = if n.x == 0. { DVec3::X } else { DVec3::Z };
            let rise = if ab.y != 0. { ab } else { ac };
            let side = axis.cross(rise);
            n = side * side.dot(n).signum();
        }
        // The bucket is only a candidate filter. Rounding it and folding negative zero
        // cannot merge distinct surfaces because overlap checks all three points in f64.
        let equation = n.extend(n.dot(a)) / n.abs().max_element();
        Some((equation.to_array().map(|x| (x as f32 + 0.).to_bits()), n))
    }

    /// Prefer the edited wall, then a stable logical layer and pigment, before animation.
    fn priority(&self) -> impl Ord + use<> {
        let mut corners = [0, 1, 2].map(|i| {
            let (rgba, normal) =
                *self.appearance.get(i).expect("one of three corners");
            let [r, g, b, layer] = rgba;
            let position = self
                .vertices
                .get(i)
                .expect("one of three positions")
                .to_array()
                .map(f64::to_bits);
            (layer, [r, g, b], position, normal)
        });
        corners.sort_unstable();
        // The final identifiers only break ties between visually identical triangles.
        (
            corners[0].0 <= CANOPY.to_bits(),
            corners,
            self.entity,
            self.triangle,
        )
    }

    /// Confirm the exact support plane before either subtracting or sharing a breakpoint.
    fn coplanar(&self, other: &Self) -> bool {
        let [a, ..] = self.vertices;
        other.vertices.iter().all(|&v| self.normal.dot(v - a) == 0.)
    }

    /// A sorted suffix starts at or beyond this face's left edge in either sweep.
    fn sweep(&self, others: &[Self], cuts: &mut Vec<(Entity, Cut)>) {
        let [min, max] = self.bounds;
        for other in others.iter().take_while(|b| b.bounds[0].x < max.x) {
            if other.bounds[0].y < max.y
                && other.bounds[1].y > min.y
                && let Some(cut) = self.overlap(other)
            {
                cuts.push(cut);
            }
        }
    }

    /// Reject parallel and touching faces before choosing the static winner.
    fn overlap(&self, other: &Self) -> Option<(Entity, Cut)> {
        if !self.coplanar(other) {
            return None;
        }
        // Test the six separating axes before dividing by area. A shared vertex must
        // stay exactly on its edge, even when the reciprocal area is inexact.
        let separates = |[p, q, r]: [DVec3; 3], vertices: [DVec3; 3]| {
            [(p, q), (q, r), (r, p)].into_iter().any(|(x, y)| {
                vertices
                    .iter()
                    .all(|&v| (y - x).cross(v - x).dot(self.normal) <= 0.)
            })
        };
        if separates(self.vertices, other.vertices)
            || separates(other.vertices, self.vertices)
        {
            return None;
        }
        // Evaluate the full material order only for a real intersection.
        let (winner, loser) = if self.priority() < other.priority() {
            (self, other)
        } else {
            (other, self)
        };
        // The winner and loser use identical in-plane axes across local mesh origins.
        let projection = Projection::from(loser.normal);
        Some((
            loser.entity,
            Cut::builder()
                .owner(winner.entity)
                .triangle(loser.triangle)
                .source(loser.vertices)
                .mask(winner.vertices.map(|p| projection.project(p)))
                .build(),
        ))
    }
}

/// Reserve space for the emitted vertices without first allocating a full-size clone.
fn copy_with_space<T: Copy>(values: &[T], extra: usize) -> Vec<T> {
    let mut copy = Vec::with_capacity(values.len() + extra);
    copy.extend_from_slice(values);
    copy
}

impl Batch {
    /// A cross-batch cut supersedes only its own triangle's local coverage.
    fn patch(&self, triangle: usize) -> Option<&Patch> {
        self.external
            .get(&triangle)
            .or_else(|| self.local.get(&triangle))
    }

    /// Reserve space for seam vertices without duplicating the input index buffer.
    fn copy_attributes(&self, source: &Mesh) -> Mesh {
        use VertexAttributeValues::*;
        // Keep the painter's packed normals and the source's upload policy so a
        // clipped render-only landmark also releases its editable buffers.
        let mut mesh = Mesh::from(Geometry::default());
        mesh.asset_usage = source.asset_usage;
        let extra = self
            .joined
            .values()
            .chain(self.external.values())
            .flat_map(|patch| &patch.pieces)
            .map(Vec::len)
            .sum::<usize>();
        for (key, attr) in source.attributes() {
            let data = match attr {
                Float32x2(values) => Float32x2(copy_with_space(values, extra)),
                Float32x3(values) => Float32x3(copy_with_space(values, extra)),
                Float32x4(values) => Float32x4(copy_with_space(values, extra)),
                Float16x4(values) => Float16x4(copy_with_space(values, extra)),
                Snorm16x2(values) => Snorm16x2(copy_with_space(values, extra)),
                other => other.clone(),
            };
            mesh.insert_attribute(*key, data);
        }
        mesh
    }

    /// Rebuild only index runs that lost coverage or gained a shared breakpoint.
    pub(super) fn clipped(&self, source: Cow<'_, Mesh>) -> Mesh {
        // A large wall needs the original indices only as input. Keep them borrowed
        // while emitting its new index stream. Reconstructed tiles already own theirs.
        let (mut mesh, indices) = match source {
            Cow::Borrowed(wall) if self.kind == SourceKind::Landmark => (
                self.copy_attributes(wall),
                Cow::Borrowed(wall.indices().expect("landmark indices")),
            ),
            other => {
                let mut mesh = other.into_owned();
                let indices =
                    mesh.remove_indices().expect("indexed horizon mesh");
                (mesh, Cow::Owned(indices))
            },
        };
        // A handful of cut triangles can sit among hundreds of thousands of intact
        // panels. Copy the untouched index runs without a per-triangle hash lookup.
        let expanded;
        let old = match indices.as_ref() {
            Indices::U16(values) => {
                expanded =
                    values.iter().copied().map(u32::from).collect::<Vec<_>>();
                &expanded
            },
            Indices::U32(values) => values,
        };
        let mut changed = self
            .local
            .keys()
            .chain(self.external.keys())
            .chain(self.joined.keys())
            .copied()
            .collect::<Vec<_>>();
        changed.sort_unstable();
        changed.dedup();
        let mut next = Vec::with_capacity(old.len() + 6 * changed.len());
        let mut cursor = 0;
        for index in changed {
            let start = 3 * index;
            let patch = self
                .joined
                .get(&index)
                .or_else(|| self.patch(index))
                .expect("changed triangle");
            next.extend_from_slice(
                old.get(cursor..start).expect("unchanged indices"),
            );
            let [i, j, k] = *old
                .get(start..)
                .and_then(|run| run.first_chunk::<3>())
                .expect("triangle indices");
            patch.emit([i, j, k].map(|i| i as usize), &mut mesh, &mut next);
            cursor = start + 3;
        }
        next.extend_from_slice(old.get(cursor..).expect("remaining indices"));
        mesh.insert_indices(Indices::U32(next));
        mesh.compress_indices();
        mesh
    }
}

impl ProxyBatches {
    /// Collect coplanar neighbors only around cut source triangles. In particular the
    /// winning wall and an uncut half of a quad may need a new vertex without losing area.
    pub(super) fn stitch(
        &mut self,
        scene: &Sources<'_, '_>,
        dirty: &mut HashSet<Entity>,
    ) {
        dirty.retain(|entity| {
            let batch = self.0.get_mut(entity).expect("dirty batch");
            let next = Patch::overlay(&batch.local, &mut batch.cuts);
            // Repainting a wall can replace its handle without changing the forest
            // it covers. Keep that tile's upload only if it is still trusted. The
            // shared-edge pass below marks it dirty again if any split point moves.
            if next == batch.external
                && batch.displayed_stamp.is_some_and(|stamp| {
                    stamp.matches(scene.meshes.get(batch.displayed))
                })
            {
                return false;
            }
            batch.external = next;
            true
        });
        // Separate distant cuts before gathering neighbors. A single global box could
        // force a large unrelated building between two edited tiles through the sweep.
        let regions = self
            .0
            .values()
            .filter(|batch| batch.visible)
            .flat_map(|batch| {
                batch.local.values().chain(batch.external.values())
            })
            .map(|patch| {
                let [a, b, c] = patch.source.map(|p| Vec3A::from(p.as_vec3()));
                Aabb3d::from_min_max(a.min(b).min(c), a.max(b).max(c))
            })
            .collect::<Vec<_>>();
        let mut planes = Planes::default();
        for (&entity, batch) in self.0.iter().filter(|(_, b)| b.visible) {
            let region = regions
                .iter()
                .copied()
                .filter(|r| batch.bounds.intersects(r))
                .reduce(|a, b| {
                    Aabb3d::from_min_max(a.min.min(b.min), a.max.max(b.max))
                });
            if let Some(region) = region {
                batch.collect(&mut planes, entity, scene, region);
            }
        }
        let mut joined = planes.shared_edges(self);
        // An unchanged edge set needs no GPU upload. Releasing the last contact also
        // drops any split-only wall, restoring its original asset without a rebuild.
        for (&entity, batch) in &mut self.0 {
            if !batch.visible {
                continue;
            }
            let next = joined.remove(&entity).unwrap_or_default();
            if batch.joined != next {
                batch.joined = next;
                dirty.insert(entity);
            }
        }
    }
}

/// Borrow vertex streams once for every face collected from a source or replayed crown.
#[derive(TypedBuilder)]
struct FaceSource<'a> {
    entity: Entity,
    origin: Vec3,
    region: Aabb3d,
    positions: &'a [[f32; 3]],
    colors: &'a VertexAttributeValues,
    #[builder(default)]
    normals: Option<&'a VertexAttributeValues>,
}

impl FaceSource<'_> {
    /// Decode the two supported color layouts only for candidate triangles.
    fn pigment(&self, i: usize) -> [f32; 4] {
        match self.colors {
            VertexAttributeValues::Float32x4(v) => {
                *v.get(i).expect("proxy color")
            },
            VertexAttributeValues::Float16x4(v) => {
                v.get(i).expect("canopy color").map(|x| x.to_f32())
            },
            _ => unreachable!("unexpected horizon pigment"),
        }
    }

    /// Match the oriented support before constructing an expensive appearance record.
    fn push(&self, planes: &mut Planes, index: usize, [i, j, k]: [usize; 3]) {
        let layer = self.pigment(i)[3];
        if layer < CANOPY {
            return;
        }
        let drop = if layer <= CANOPY { CROWN_DROP } else { 0. };
        let vertices = [i, j, k].map(|idx| {
            let p = Vec3::from_array(
                *self.positions.get(idx).expect("proxy point"),
            );
            Face::world(p, self.origin, drop)
        });
        // The bounding boxes are conservative filters only, never plane identities.
        let [p, q, r] = vertices.map(|v| v.as_vec3());
        if p.min(q).min(r).cmpgt(self.region.max.into()).any()
            || p.max(q).max(r).cmplt(self.region.min.into()).any()
        {
            return;
        }
        let Some((plane, normal)) = Face::plane(vertices) else {
            return;
        };
        // Reject one-sided keys before allocating faces or decoding their appearance.
        let groups = if let Some(second) = &mut planes.second {
            if !planes.first.contains_key(&plane) {
                return;
            }
            second
        } else {
            &mut planes.first
        };
        // Compute both intervals only once, even for thousands of faces in one wall.
        let projection = Projection::from(normal);
        let [a, b, c] = vertices.map(|v| projection.project(v));
        // Keep the shader transform separate from the apparent translation of the
        // first corner. The latter includes the rounding of both vertical operations.
        let local =
            Vec3::from_array(*self.positions.get(i).expect("proxy anchor"));
        let frame = Frame {
            origin: projection.project(self.origin.as_dvec3()).as_vec2(),
            drop: projection.project(DVec3::Y * f64::from(drop)).as_vec2(),
            corner_shift: a - projection.project(local.as_dvec3()),
        };
        let appearance = [i, j, k].map(|index| {
            let normal = match self.normals {
                Some(VertexAttributeValues::Float32x3(v)) => {
                    v.get(index).expect("face normal").map(f32::to_bits)
                },
                Some(VertexAttributeValues::Snorm16x2(v)) => {
                    let [x, y] = v
                        .get(index)
                        .expect("packed normal")
                        .map(|x| u32::from(x.cast_unsigned()));
                    [x, y, 0]
                },
                _ => [0; 3],
            };
            (self.pigment(index).map(f32::to_bits), normal)
        });
        // A ring band or a cap normally contributes just two triangles.
        groups
            .entry(plane)
            .or_insert_with(|| Vec::with_capacity(2))
            .push(
                Face::builder()
                    .entity(self.entity)
                    .triangle(index)
                    .vertices(vertices)
                    .frame(frame)
                    .appearance(appearance)
                    .normal(normal)
                    .bounds([a.min(b).min(c), a.max(b).max(c)])
                    .build(),
            );
    }
}

/// The painter has one independent quad per side. Arbitrary edits require the full index stream.
pub(super) enum Panels<'a> {
    All,
    Repeated(&'a [bool]),
    Landmark(&'a LandmarkPanels),
}

type FaceGroups = HashMap<[u32; 4], Vec<Face>>;

/// The second input may only populate keys already seen in the first input.
/// Keeping both slices separate makes same-batch pairs impossible in a cross sweep.
#[derive(Default)]
pub(super) struct Planes {
    first: FaceGroups,
    second: Option<FaceGroups>,
}

impl Planes {
    /// Collect breakpoints from all surviving polygons before changing either side.
    fn shared_edges(self, batches: &ProxyBatches) -> HashMap<Entity, Patches> {
        let mut joined = HashMap::<Entity, Patches>::default();
        for mut plane in self.first.into_values() {
            // The f32 plane key is conservative. As in the overlap test, never weld
            // distinct planes just because their bucket keys round to the same value.
            let patch = |face: &Face| {
                batches
                    .0
                    .get(&face.entity)
                    .expect("live face")
                    .patch(face.triangle)
            };
            while let Some(i) =
                plane.iter().position(|face| patch(face).is_some())
            {
                let seed = plane.swap_remove(i);
                let mut faces = Vec::new();
                faces.extend(plane.extract_if(.., |face| seed.coplanar(face)));
                let projection = Projection::from(seed.normal);
                faces.push(seed);
                let mut points = Vec::new();
                let mut originals = HashSet::default();
                for face in &faces {
                    let corners = face.vertices.map(|v| projection.project(v));
                    originals.extend(corners.map(Breakpoints::key));
                    if let Some(patch) = patch(face) {
                        points.extend(patch.pieces.iter().flatten().copied());
                    } else {
                        points.extend(corners);
                    }
                }
                let points = Breakpoints::new(points, &originals);
                // Register actual incident polygons *after* splitting. An unrelated far
                // origin on the same plane must not coarsen a nearby, finer seam.
                let mut frames =
                    HashMap::<_, (Vec<Frame>, Option<DVec2>)>::default();
                let mut stitched = Vec::with_capacity(faces.len());
                for face in faces {
                    let mut piece =
                        patch(&face).cloned().unwrap_or_else(|| {
                            Patch::new(face.vertices, face.normal)
                        });
                    let changed = piece.stitch(&points);
                    let frame = face.frame;
                    for &point in piece.pieces.iter().flatten() {
                        let (group, _) =
                            frames.entry(Breakpoints::key(point)).or_default();
                        if !group.contains(&frame) {
                            group.push(frame);
                        }
                    }
                    stitched.push((
                        face.entity,
                        face.triangle,
                        frame,
                        piece,
                        changed,
                    ));
                }
                for (entity, triangle, frame, mut piece, changed) in stitched {
                    for &point in piece.pieces.iter().flatten() {
                        let key = Breakpoints::key(point);
                        let (group, target) =
                            frames.get_mut(&key).expect("registered point");
                        // Keep the unsnapped edge for ear tests. Even a single-frame face must
                        // project through its actual origin and crown drop so a vertical side
                        // spanning f32 ULP boundaries stays welded to its own horizontal cap.
                        let world = target
                            .get_or_insert_with(|| Frame::common(point, group));
                        let local = frame.local(*world);
                        // Compare against the actual fallback in Patch::emit, including
                        // the f32 error already present in the source corner height.
                        if local != (point - frame.corner_shift).as_vec2() {
                            piece.aligned.insert(key, local);
                        }
                    }
                    if changed || !piece.aligned.is_empty() {
                        joined
                            .entry(entity)
                            .or_default()
                            .insert(triangle, piece);
                    }
                }
            }
        }
        joined
    }

    /// Restrict the next collection to oriented planes present in the common volume.
    pub(super) fn begin_second(&mut self) -> bool {
        self.second = Some(FaceGroups::default());
        !self.first.is_empty()
    }

    /// Each generated crown band or cap is a convex quad. Its two triangles share only
    /// their diagonal, so a local overlap requires a second quad on the same oriented plane.
    pub(super) fn crowns(
        mesh: &Mesh,
        origin: Vec3,
        first: usize,
        region: Aabb3d,
    ) -> Patches {
        let panels = mesh.indices().expect("indexed tile").len() / 6;
        let mut seen = HashMap::<_, usize>::with_capacity(panels - first / 2);
        let mut repeated = vec![false; panels];
        let triangles = mesh.triangles().expect("tile triangles");
        for (index, tri) in triangles.step_by(2).enumerate().skip(first / 2) {
            let points =
                tri.vertices.map(|p| Face::world(p, origin, CROWN_DROP));
            let Some((plane, _)) = Face::plane(points) else {
                continue;
            };
            // Equal planes must have equal offsets. Storing only that scalar keeps the common
            // case compact. The full plane and area checks below reject any false matches.
            if let Some(previous) = seen.insert(plane[3], index) {
                *repeated.get_mut(previous).expect("previous panel") = true;
                *repeated.get_mut(index).expect("current panel") = true;
            }
        }
        Self::local(mesh, origin, region, Some(&repeated))
    }

    /// A local cut has no external owner and survives hiding or showing the source.
    pub(super) fn local(
        mesh: &Mesh,
        origin: Vec3,
        region: Aabb3d,
        panels: Option<&[bool]>,
    ) -> Patches {
        let mut planes = Self::default();
        planes.add(
            (Entity::PLACEHOLDER, 0),
            mesh,
            origin,
            region,
            panels.map_or(Panels::All, Panels::Repeated),
        );
        let mut cuts = planes
            .resolve()
            .into_iter()
            .map(|(_, cut)| cut)
            .collect::<Vec<_>>();
        Patch::overlay(&Patches::default(), &mut cuts)
    }

    /// Bucket oriented proxy planes only. Ground morphs independently and cannot own a tie.
    pub(super) fn add(
        &mut self,
        (entity, first): (Entity, usize),
        mesh: &Mesh,
        origin: Vec3,
        region: Aabb3d,
        panels: Panels<'_>,
    ) {
        // Bevy can already have extracted a mesh without a retained CPU snapshot.
        let (
            Ok(Some(VertexAttributeValues::Float32x3(positions))),
            Ok(Some(colors)),
            Ok(Some(indices)),
        ) = (
            mesh.try_attribute_option(Mesh::ATTRIBUTE_POSITION),
            mesh.try_attribute_option(Mesh::ATTRIBUTE_COLOR),
            mesh.try_indices_option(),
        )
        else {
            return;
        };
        let source = FaceSource::builder()
            .entity(entity)
            .origin(origin)
            .region(region)
            .positions(positions)
            .colors(colors)
            .normals(
                mesh.try_attribute_option(Mesh::ATTRIBUTE_NORMAL)
                    .ok()
                    .flatten(),
            )
            .build();
        // A cached panel number addresses four vertices. Only use it while the
        // live streams still have the layout that produced the worker index.
        if let Panels::Landmark(index) = panels
            && indices.len() == index.stamp.indices
            && positions.len() >= (indices.len() / 6) * 4
            && colors.len() >= positions.len()
        {
            // Both directions can occupy one row of a checkerboard. Reject rows on
            // neither oriented plane before walking any of their individual quads.
            for (&(axis, value), group) in &index.groups {
                let offset = f32::from_bits(value) + origin[axis];
                if offset < region.min[axis] || offset > region.max[axis] {
                    continue;
                }
                if self.second.is_some()
                    && ![-1_f32, 1.].into_iter().any(|sign| {
                        let mut key = [0; 4];
                        *key.get_mut(axis).expect("landmark plane axis") =
                            sign.to_bits();
                        key[3] = (offset * sign + 0.).to_bits();
                        self.first.contains_key(&key)
                    })
                {
                    continue;
                }
                for &panel in group {
                    let panel = panel as usize;
                    let i = panel * 4;
                    source.push(self, panel * 2, [i, i + 1, i + 2]);
                    source.push(self, panel * 2 + 1, [i, i + 2, i + 3]);
                }
            }
            return;
        }
        let mut indices = indices.iter();
        let mut triangle = first;
        while let (Some(i), Some(j), Some(k)) =
            (indices.next(), indices.next(), indices.next())
        {
            let index = triangle;
            triangle += 1;
            if let Panels::Repeated(keep) = panels
                && keep.get(index / 2) != Some(&true)
            {
                continue;
            }
            source.push(self, index, [i, j, k]);
        }
    }

    /// Merge the two ordered streams by their left endpoints. Each face only sees the
    /// opposite, not-yet-visited suffix, including equal-start pairs exactly once.
    pub(super) fn resolve(mut self) -> Vec<(Entity, Cut)> {
        let mut cuts = Vec::new();
        let order =
            |a: &Face, b: &Face| a.bounds[0].x.total_cmp(&b.bounds[0].x);
        if let Some(second) = self.second {
            // The second map contains exactly the intersection. Never sort a unilateral plane.
            for (key, mut right) in second {
                let left = self.first.get_mut(&key).expect("matched plane");
                left.sort_unstable_by(order);
                right.sort_unstable_by(order);
                let (mut a, mut b) = (left.as_slice(), right.as_slice());
                while let (Some((x, xs)), Some((y, ys))) =
                    (a.split_first(), b.split_first())
                {
                    if x.bounds[0].x <= y.bounds[0].x {
                        x.sweep(b, &mut cuts);
                        a = xs;
                    } else {
                        y.sweep(a, &mut cuts);
                        b = ys;
                    }
                }
            }
        } else {
            // Only the local pass compares members of the same source.
            for mut group in self.first.into_values().filter(|v| v.len() > 1) {
                group.sort_unstable_by(order);
                let mut rest = group.as_slice();
                while let Some((face, tail)) = rest.split_first() {
                    face.sweep(tail, &mut cuts);
                    rest = tail;
                }
            }
        }
        cuts
    }
}
