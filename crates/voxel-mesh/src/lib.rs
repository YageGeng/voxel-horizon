//! Chunk mesh generation: face culling, ambient occlusion and
//! translucent sorting.

mod ao;
mod buffers;
mod fluid;
mod greedy;
mod light;
mod mesher;
mod packed;
mod plant;
mod surface;
mod water;

pub use buffers::{ChunkMeshData, MeshBuffers};
// Publish surface currents alongside the landings already consumed by spray.
pub use fluid::{WaterFlow, WaterImpact};
pub use mesher::{ChunkMesher, MeshScratch};
pub use packed::{PackedVertex, WaterCurrent};
pub use plant::PlantInstance;
pub use surface::{CellSurface, FaceSpan, SurfaceQuad};

pub use light::{CellLights, LightLevels};
pub use water::WaterVolume;
