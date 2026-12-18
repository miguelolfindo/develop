//! Drawing the picture inside egui's render pass.

use eframe::{egui, egui_wgpu, wgpu};

use develop_engine::pipeline::ImageRenderer;

/// Paint callback: egui sets the viewport to the callback rect, we draw one triangle over it.
pub struct ImageCallback {
    /// Draw with the "before" settings (A/B split) instead of the current ones.
    pub before: bool,
}

impl egui_wgpu::CallbackTrait for ImageCallback {
    fn paint<'a>(
        &'a self,
        _info: egui::PaintCallbackInfo,
        render_pass: &mut wgpu::RenderPass<'a>,
        resources: &'a egui_wgpu::CallbackResources,
    ) {
        let Some(renderer) = resources.get::<ImageRenderer>() else { return };
        renderer.draw(render_pass, self.before);
    }
}
