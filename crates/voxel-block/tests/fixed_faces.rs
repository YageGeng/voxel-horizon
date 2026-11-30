//! Fixed-geometry construction through the public block state API.

use glam::{IVec3, Vec3};
use voxel_block::{BakedFace, BlockState, TextureRef, TileKey};

/// Faces supplied by external builders stay together at every world position.
#[test]
fn builder_faces_remain_a_fixed_group() {
    let face = BakedFace::builder()
        .corners([Vec3::ZERO, Vec3::Z, Vec3::X + Vec3::Z, Vec3::X])
        .normal(Vec3::Y)
        .uvs(TileKey::UVS)
        .texture(TextureRef { base_layer: 7 })
        .build();
    let state = BlockState::builder()
        .block(3)
        .faces(vec![face.clone()])
        .build();

    for cell in [IVec3::ZERO, IVec3::new(-19, 2, 71)] {
        let mut groups = Vec::new();
        state.for_each_face_group(cell, |faces| groups.push(faces));
        assert_eq!(groups, [std::slice::from_ref(&face)]);
    }
}
