//! Drawing the picture inside egui's render pass.

use eframe::{egui, egui_wgpu, wgpu};

use develop_engine::pipeline::ImageRenderer;

/// Paint callback: egui sets the viewport to the callback rect, we draw one triangle over it.
pub struct ImageCallback {
    /// Draw with the "before" settings (A/B split) instead of the current ones.
    pub before: bool,
    /// While a slider is dragged: draw at this smaller size (physical pixels) and stretch it over
    /// the canvas, so the picture keeps up on a basic graphics chip. None: full size.
    pub draft: Option<(u32, u32)>,
}

impl egui_wgpu::CallbackTrait for ImageCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        _screen: &egui_wgpu::ScreenDescriptor,
        encoder: &mut wgpu::CommandEncoder,
        resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if let (Some(size), false) = (self.draft, self.before) {
            if let Some(renderer) = resources.get_mut::<ImageRenderer>() {
                renderer.render_draft(device, encoder, size);
            }
        }
        Vec::new()
    }

    fn paint<'a>(
        &'a self,
        _info: egui::PaintCallbackInfo,
        render_pass: &mut wgpu::RenderPass<'a>,
        resources: &'a egui_wgpu::CallbackResources,
    ) {
        let Some(renderer) = resources.get::<ImageRenderer>() else { return };
        if self.draft.is_some() && !self.before && renderer.draw_draft(render_pass) {
            return;
        }
        renderer.draw(render_pass, self.before);
    }
}
