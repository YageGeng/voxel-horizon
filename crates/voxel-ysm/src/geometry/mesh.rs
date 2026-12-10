//! Bakes cubes into one skinned triangle mesh, following YSM's `GeoBuilder`: X is negated,
//! faces wind counter-clockwise seen from outside, and a cube's own rotation is applied
//! about its pivot.

use glam::{Vec2, Vec3};

use crate::frame::YsmFrame;

use super::file::{CubeFile, FaceFile, UvFile};

/// Vertex streams of a model in its rest frame; vertex `i` belongs to bone `joints[i]`.
#[derive(Clone, Debug, Default)]
pub struct MeshData {
    /// Positions in blocks.
    pub positions: Vec<[f32; 3]>,
    /// Unit normals.
    pub normals: Vec<[f32; 3]>,
    /// Texture coordinates from 0 to 1.
    pub uvs: Vec<[f32; 2]>,
    /// The bone each vertex follows.
    pub joints: Vec<u16>,
    /// Triangles.
    pub indices: Vec<u32>,
}

/// One quad: corners in GeoBuilder's order and its UV rectangle in texels.
struct Quad {
    /// The corners, counter-clockwise from outside.
    corners: [Vec3; 4],
    /// The rectangle's corner.
    uv: Vec2,
    /// The rectangle's extent, negative to flip.
    size: Vec2,
}

/// Appends cubes to a mesh.
pub(super) struct CubeBaker<'a> {
    /// The mesh being built.
    pub mesh: &'a mut MeshData,
    /// The texture size in texels.
    pub texture: Vec2,
}

impl CubeBaker<'_> {
    /// Appends `cube` for bone `joint`, whose own inflate and mirror apply when the cube
    /// gives none.
    pub(super) fn cube(
        &mut self,
        cube: &CubeFile,
        joint: u16,
        bone_inflate: f32,
        bone_mirror: bool,
    ) {
        let inflate = Vec3::splat(cube.inflate.unwrap_or(bone_inflate) / 16.);
        let sx = cube.size[0];
        let min =
            Vec3::new(-(cube.origin[0] + sx), cube.origin[1], cube.origin[2])
                / 16.
                - inflate;
        let max = min + Vec3::from(cube.size) / 16. + 2. * inflate;
        // GeoBuilder's corners p1..p8: bit 2 is +X, bit 1 is +Y, bit 0 is +Z.
        let p = |i: usize| {
            Vec3::new(
                if i & 4 == 0 { min.x } else { max.x },
                if i & 2 == 0 { min.y } else { max.y },
                if i & 1 == 0 { min.z } else { max.z },
            )
        };
        let (p1, p2, p3, p4, p5, p6, p7, p8) =
            (p(0), p(1), p(2), p(3), p(4), p(5), p(6), p(7));
        let west = [p4, p3, p1, p2];
        let east = [p7, p8, p6, p5];
        let north = [p3, p7, p5, p1];
        let south = [p8, p4, p2, p6];
        let up = [p4, p8, p7, p3];
        let down = [p1, p5, p6, p2];
        // A mirrored layout swaps the east and west corners (and, per face, up and down).
        let mirrored = bone_mirror || cube.mirror;
        let (west, east) = if mirrored { (east, west) } else { (west, east) };
        let quads: [Option<Quad>; 6] = match &cube.uv {
            Some(UvFile::Box(uv)) => {
                let (u, v) = (uv[0], uv[1]);
                let [x, y, z] = cube.size.map(f32::floor);
                let quad = |corners, uv: [f32; 2], size: [f32; 2]| {
                    Some(Quad {
                        corners,
                        uv: uv.into(),
                        size: size.into(),
                    })
                };
                [
                    quad(west, [u + z + x, v + z], [z, y]),
                    quad(east, [u, v + z], [z, y]),
                    quad(north, [u + z, v + z], [x, y]),
                    quad(south, [u + z + x + z, v + z], [x, y]),
                    quad(up, [u + z, v], [x, z]),
                    quad(down, [u + z + x, v + z], [x, -z]),
                ]
            },
            Some(UvFile::Faces(faces)) => {
                let (up, down) = if mirrored { (down, up) } else { (up, down) };
                let quad = |corners, face: &Option<FaceFile>| {
                    face.as_ref().map(|face| Quad {
                        corners,
                        uv: face.uv.into(),
                        size: face.uv_size.into(),
                    })
                };
                [
                    quad(west, &faces.west),
                    quad(east, &faces.east),
                    quad(north, &faces.north),
                    quad(south, &faces.south),
                    quad(up, &faces.up),
                    quad(down, &faces.down),
                ]
            },
            None => [None, None, None, None, None, None],
        };
        let pivot = Vec3::from(cube.pivot).bedrock_point();
        let turn = Vec3::from(cube.rotation).bedrock_rotation().euler_quat();
        for quad in quads.into_iter().flatten() {
            self.quad(&quad, cube.mirror, joint, |corner| {
                pivot + turn * (corner - pivot)
            });
        }
    }

    /// Appends `quad` turned by `place`; a mirrored cube flips its texture horizontally.
    /// Degenerate quads (zero area) are skipped.
    fn quad(
        &mut self,
        quad: &Quad,
        mirror: bool,
        joint: u16,
        place: impl Fn(Vec3) -> Vec3,
    ) {
        let corners = quad.corners.map(place);
        let normal = (corners[1] - corners[0]).cross(corners[2] - corners[0]);
        if normal.length_squared() <= f32::EPSILON * f32::EPSILON {
            return;
        }
        let normal = normal.normalize();
        let (u1, v1) = (quad.uv / self.texture).into();
        let (u2, v2) = ((quad.uv + quad.size) / self.texture).into();
        // GeoBuilder's corner UVs: the first corner takes u2 unless the cube is mirrored.
        let uvs = if mirror {
            [[u1, v1], [u2, v1], [u2, v2], [u1, v2]]
        } else {
            [[u2, v1], [u1, v1], [u1, v2], [u2, v2]]
        };
        let base = u32::try_from(self.mesh.positions.len()).unwrap_or(u32::MAX);
        for (corner, uv) in corners.into_iter().zip(uvs) {
            self.mesh.positions.push(corner.into());
            self.mesh.normals.push(normal.into());
            self.mesh.uvs.push(uv);
            self.mesh.joints.push(joint);
        }
        self.mesh.indices.extend([
            base,
            base + 1,
            base + 2,
            base,
            base + 2,
            base + 3,
        ]);
    }
}
