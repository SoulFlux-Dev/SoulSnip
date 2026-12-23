//! Comment metadata serialization and normalization for review document revisions.

use super::*;

/// Catalog revisions already own the flattened, masked raster. Retain only
/// target identity and geometry here, never hidden image recovery pixels.
pub(super) fn flattened(
    canvas: &CanvasState,
    name: &str,
) -> Result<SmartPngMetadata, SmartPngError> {
    if is_canvas_aligned(canvas) {
        flattened_from_aligned(canvas, name)
    } else {
        let aligned = aligned(canvas);
        flattened_from_aligned(&aligned, name)
    }
}

fn flattened_from_aligned(
    canvas: &CanvasState,
    name: &str,
) -> Result<SmartPngMetadata, SmartPngError> {
    let image_width = canvas.viewport.image_size.x.round().max(1.0) as u32;
    let image_height = canvas.viewport.image_size.y.round().max(1.0) as u32;
    let img_size = egui::vec2(image_width as f32, image_height as f32);

    let annotations = canvas
        .scene
        .annotations
        .iter()
        .map(|a| crate::smart_png::annotation_to_record(a, img_size))
        .collect();
    let flattened_image_targets = canvas
        .scene
        .flattened_image_targets()
        .iter()
        .cloned()
        .chain(canvas.raster.pasted_layers.iter().map(|layer| {
            crate::canvas::FlattenedImageTarget { id: layer.id, rect: layer.rect }
        }))
        .collect();
    let mut voice_memos = Vec::with_capacity(canvas.voice_memos.len());
    for clip in &canvas.voice_memos {
        let track = clip
            .to_mp3_smart_png_track()
            .map_err(|e| SmartPngError::InvalidJson(e.to_string()))?;
        voice_memos.push(track);
    }

    let metadata = SmartPngMetadata {
        flattened_image_targets,
        attached_comments: canvas.live_attached_comments(),
        version: crate::smart_png::SMART_PNG_VERSION.to_owned(),
        document_name: name.to_owned(),
        image_width,
        image_height,
        zoom: 1.0,
        pan_offset: [0.0, 0.0],
        annotations,
        overview_notes: canvas.overview_notes.clone(),
        clean_png_b64: None,
        voice_memos,
        pasted_layers: Vec::new(),
    };
    metadata.validate_geometry()?;
    metadata.validate_attached_comments()?;
    Ok(metadata)
}
