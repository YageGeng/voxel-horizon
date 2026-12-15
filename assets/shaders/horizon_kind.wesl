// Vertex alpha is a material code shared with horizon/mesh.rs. Only a ground
// pigment texture uses the canopy value to mark water rather than geometry.
const GROUND: f32 = 0.0;
const CANOPY: f32 = 1.0;
const WALL: f32 = 2.0;
const LAMP: f32 = 3.0;
const TEXTURED_WALL: f32 = 5.0;

// Use midpoints so raster interpolation cannot reclassify a constant face.
const CANOPY_START = (GROUND + CANOPY) * 0.5;
const WALL_START = (CANOPY + WALL) * 0.5;
const LAMP_START = (WALL + LAMP) * 0.5;
