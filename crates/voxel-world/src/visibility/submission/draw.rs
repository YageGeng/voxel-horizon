//! Bevy's standard voxel material bindings with a view-specific indexed draw at the end.
use bevy::{
    core_pipeline::core_3d::AlphaMask3d,
    ecs::{
        query::ROQueryItem,
        system::{SystemParamItem, lifetimeless::SRes},
    },
    pbr::{
        DrawMesh, SetMaterialBindGroup, SetMeshBindGroup, SetMeshViewBindGroup,
        SetMeshViewBindingArrayBindGroup,
    },
    render::{
        mesh::RenderMeshBufferInfo,
        render_phase::{
            PhaseItem, PhaseItemExtraIndex, RenderCommand, RenderCommandResult,
            SetItemPipeline, TrackedRenderPass,
        },
        view::ExtractedView,
    },
};

use super::ViewTerrain;

/// Only the main alpha-mask phase uses partial geometry. All material and lighting bindings are standard.
pub(super) type DrawTerrain = (
    SetItemPipeline,
    SetMeshViewBindGroup<0>,
    SetMeshViewBindingArrayBindGroup<1>,
    SetMeshBindGroup<2>,
    SetMaterialBindGroup<3>,
    DrawIndexRanges,
);

pub(super) struct DrawIndexRanges;

impl RenderCommand<AlphaMask3d> for DrawIndexRanges {
    type Param = (
        SRes<ViewTerrain>,
        <DrawMesh as RenderCommand<AlphaMask3d>>::Param,
    );
    type ViewQuery = (
        &'static ExtractedView,
        <DrawMesh as RenderCommand<AlphaMask3d>>::ViewQuery,
    );
    type ItemQuery = ();

    /// Draws selected index runs with the original vertex allocation, base instance and shader decode metadata.
    fn render<'w>(
        item: &AlphaMask3d,
        (view, prepared): ROQueryItem<'_, '_, Self::ViewQuery>,
        _: Option<()>,
        (terrain, standard): SystemParamItem<'w, '_, Self::Param>,
        pass: &mut TrackedRenderPass<'w>,
    ) -> RenderCommandResult {
        let ranges = terrain
            .views
            .get(&view.retained_view_entity.main_entity.id())
            .and_then(|draws| draws.meshes.get(&item.bin_key.asset_id))
            .and_then(|draw| draw.indices.as_ref());
        let Some(ranges) = ranges.filter(|_| {
            item.batch_range().len() == 1
                && !matches!(
                    item.extra_index(),
                    PhaseItemExtraIndex::IndirectParametersIndex { .. }
                )
        }) else {
            return DrawMesh::render(item, prepared, Some(()), standard, pass);
        };
        let (meshes, instances, _, cache, allocator, preprocess, _) = standard;
        if let Some(pipelines) = preprocess
            && (!prepared
                || pipelines
                    .direct_preprocess
                    .pipeline_id
                    .and_then(|id| cache.get_compute_pipeline(id))
                    .is_none())
        {
            return RenderCommandResult::Skip;
        }
        let Some(id) = instances.mesh_asset_id(item.main_entity()) else {
            return RenderCommandResult::Skip;
        };
        let Some(mesh) = meshes.into_inner().get(id) else {
            return RenderCommandResult::Skip;
        };
        let RenderMeshBufferInfo::Indexed { index_format, .. } =
            mesh.buffer_info
        else {
            return RenderCommandResult::Skip;
        };
        let allocator = allocator.into_inner();
        let (Some(vertices), Some(indices)) = (
            allocator.mesh_vertex_slice(&id),
            allocator.mesh_index_slice(&id),
        ) else {
            return RenderCommandResult::Skip;
        };
        pass.set_vertex_buffer(0, vertices.buffer.slice(..));
        pass.set_index_buffer(indices.buffer.slice(..), index_format);
        for range in ranges.iter() {
            pass.draw_indexed(
                indices.range.start + range.start
                    ..indices.range.start + range.end,
                vertices.range.start as i32,
                item.batch_range().clone(),
            );
        }
        RenderCommandResult::Success
    }
}
