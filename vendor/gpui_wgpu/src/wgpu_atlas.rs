use anyhow::{Context as _, Result};
use etagere::{AtlasAllocator, size2};
use gpui::{
    AtlasBackend, AtlasInvalidationFlag, AtlasKey, AtlasState, AtlasTextureId, AtlasTextureKind, AtlasTextureList,
    AtlasTile, Bounds, DevicePixels, PlatformAtlas, Point, RenderImageParams, Size,
};
use parking_lot::Mutex;
use std::{
    borrow::Cow,
    ops,
    sync::{Arc, Weak},
};

use crate::WgpuContext;

fn device_size_to_etagere(size: Size<DevicePixels>) -> etagere::Size {
    size2(size.width.0, size.height.0)
}

fn etagere_point_to_device(point: etagere::Point) -> Point<DevicePixels> {
    Point {
        x: DevicePixels(point.x),
        y: DevicePixels(point.y),
    }
}

/// Edge of the first atlas texture of each kind, in device pixels (Mandara
/// patch; upstream always uses [`MAX_DEFAULT_ATLAS_EDGE_PX`]).
const INITIAL_ATLAS_EDGE_PX: u32 = 256;
/// Upstream's atlas texture edge, the cap for grown textures, in device pixels.
const MAX_DEFAULT_ATLAS_EDGE_PX: u32 = 1024;
/// Doublings from [`INITIAL_ATLAS_EDGE_PX`] to [`MAX_DEFAULT_ATLAS_EDGE_PX`].
const ATLAS_EDGE_DOUBLINGS: u32 = 2;

/// Tiles longer than this on either side get a texture of exactly their size,
/// so their memory goes when they do.
const DEDICATED_TEXTURE_THRESHOLD: i32 = 512;
const MAX_PACKED_TILES_PER_TEXTURE: u32 = 16_384;

fn is_dedicated_size(size: Size<DevicePixels>) -> bool {
    size.width.0 > DEDICATED_TEXTURE_THRESHOLD || size.height.0 > DEDICATED_TEXTURE_THRESHOLD
}

/// The textures of large images in use on a device (Mandara patch 36): a
/// picture several windows show is uploaded and held once. The windows' own
/// references keep it; it goes with the last of them.
#[derive(Clone, Default)]
pub(crate) struct SharedImages(Arc<Mutex<Vec<(RenderImageParams, Weak<wgpu::Texture>)>>>);

impl SharedImages {
    fn get(&self, image: &RenderImageParams) -> Option<Arc<wgpu::Texture>> {
        self.0.lock().iter().find(|(of, _)| of == image)?.1.upgrade()
    }

    fn put(&self, image: &RenderImageParams, texture: &Arc<wgpu::Texture>) {
        let mut images = self.0.lock();
        images.retain(|(of, texture)| of != image && texture.strong_count() > 0);
        images.push((*image, Arc::downgrade(texture)));
    }
}

/// The textures, and whether glyph tiles went: read every frame, so without
/// taking the lock.
pub struct WgpuAtlas(Mutex<AtlasState<WgpuAtlasTextures>>, AtlasInvalidationFlag);

struct WgpuAtlasTextures {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    max_texture_size: u32,
    color_texture_format: wgpu::TextureFormat,
    images: SharedImages,
    storage: WgpuAtlasStorage,
    next_texture_generation: u64,
    /// Textures were dropped that work sent to the GPU may still use, so
    /// their memory only goes once the device is polled after that work
    /// (Mandara patch 29: from the renderer's idle release).
    reclaim_pending: bool,
}

pub struct WgpuTextureInfo {
    pub view: wgpu::TextureView,
    /// Distinguishes new textures that reuse an [`AtlasTextureId`].
    pub generation: u64,
    /// Width and height in texels (Mandara patch 16: transitions address
    /// their tiles in texture coordinates).
    pub size: [u32; 2],
}

impl WgpuAtlas {
    pub fn new(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        color_texture_format: wgpu::TextureFormat,
    ) -> Self {
        Self::sharing(device, queue, color_texture_format, SharedImages::default())
    }

    fn sharing(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        color_texture_format: wgpu::TextureFormat,
        images: SharedImages,
    ) -> Self {
        let max_texture_size = device.limits().max_texture_dimension_2d;
        let state = AtlasState::new(WgpuAtlasTextures {
            device,
            queue,
            max_texture_size,
            color_texture_format,
            images,
            storage: WgpuAtlasStorage::default(),
            next_texture_generation: 0,
            reclaim_pending: false,
        });
        let glyphs_invalidated = state.glyphs_invalidated_flag();
        WgpuAtlas(Mutex::new(state), glyphs_invalidated)
    }

    pub fn from_context(context: &WgpuContext) -> Self {
        Self::sharing(
            context.device.clone(),
            context.queue.clone(),
            context.color_texture_format(),
            context.images.clone(),
        )
    }

    /// Uploads are staged when inserted; retained for the renderer's frame hook.
    // Mandara patch 13: wgpu owns staging memory before `write_texture` returns.
    pub fn before_frame(&self) {}

    /// Mandara patch 29: whether the memory of dropped textures may still be
    /// held for work the GPU had not finished.
    pub fn reclaim_pending(&self) -> bool {
        self.0.lock().backend.reclaim_pending
    }

    /// Mandara patch 29: gives back the memory of dropped textures the GPU is
    /// done with. Never waits. What is still in use stays pending, unless the
    /// drop is `settled`: long enough ago that later submissions, which look
    /// too, cover anything left.
    pub fn reclaim(&self, settled: bool) {
        let device = {
            let lock = self.0.lock();
            if !lock.backend.reclaim_pending {
                return;
            }
            lock.backend.device.clone()
        };
        let pending = match device.poll(wgpu::PollType::Poll) {
            Ok(status) => !settled && !matches!(status, wgpu::PollStatus::QueueEmpty),
            Err(error) => {
                log::debug!("atlas reclaim poll skipped: {error}");
                false
            }
        };
        self.0.lock().backend.reclaim_pending = pending;
    }

    /// Returns the view backing `id`, or `None` once every tile in it has been
    /// removed. A scene can still reference such a texture when a cached view
    /// replays a paint from before the image was dropped, so callers must skip
    /// those sprites rather than assume the texture exists.
    pub fn get_texture_info(&self, id: AtlasTextureId) -> Option<WgpuTextureInfo> {
        let lock = self.0.lock();
        let texture = lock.backend.storage.get(id)?;
        Some(WgpuTextureInfo {
            view: texture.view.clone(),
            generation: texture.generation,
            size: [texture.texture.width(), texture.texture.height()],
        })
    }

    /// Clears all cached textures and tiles, forcing them to be recreated.
    /// Use this for incremental recovery when the device is still valid.
    pub fn clear(&self) {
        self.0.lock().clear(|textures| {
            textures.reclaim_pending |= textures.storage.has_live_textures();
            textures.storage = WgpuAtlasStorage::default();
        });
    }

    /// Handles device lost by clearing all textures and cached tiles.
    /// The atlas will lazily recreate textures as needed on subsequent frames.
    pub fn handle_device_lost(&self, context: &WgpuContext) {
        self.0.lock().clear(|textures| {
            textures.device = context.device.clone();
            textures.queue = context.queue.clone();
            textures.color_texture_format = context.color_texture_format();
            textures.images = context.images.clone();
            textures.storage = WgpuAtlasStorage::default();
            textures.reclaim_pending = false;
        });
    }
}

impl PlatformAtlas for WgpuAtlas {
    fn get_or_insert_with<'a>(
        &self,
        key: AtlasKey,
        build: &mut dyn FnMut() -> Result<Option<(Size<DevicePixels>, Cow<'a, [u8]>)>>,
    ) -> Result<Option<AtlasTile>> {
        self.0.lock().get_or_insert_with(key, build)
    }

    fn remove(&self, key: &AtlasKey) {
        self.0.lock().remove(key);
        self.reclaim(false);
    }

    fn remove_where(&self, predicate: &mut dyn FnMut(&AtlasKey) -> bool) {
        self.0.lock().remove_where(predicate);
        self.reclaim(false);
    }

    fn texture_bytes(&self, texture_id: AtlasTextureId) -> usize {
        self.0.lock().texture_bytes(texture_id)
    }

    fn take_glyphs_invalidated(&self) -> bool {
        self.1.take()
    }
}

impl AtlasBackend for WgpuAtlasTextures {
    fn insert(
        &mut self,
        kind: AtlasTextureKind,
        image: Option<&RenderImageParams>,
        size: Size<DevicePixels>,
        bytes: &[u8],
    ) -> Result<AtlasTile> {
        // Mandara patch 36: another window may hold this picture already.
        let shared = image.filter(|_| is_dedicated_size(size));
        let there = shared.and_then(|image| self.images.get(image));
        let uploaded = there.is_some();
        let tile = self.allocate(size, kind, image.is_some(), there).context("failed to allocate")?;
        if !uploaded {
            self.upload_texture(tile.texture_id, tile.bounds, bytes);
            if let Some((image, texture)) = shared.zip(self.storage.get(tile.texture_id)) {
                self.images.put(image, &texture.texture);
            }
        }
        Ok(tile)
    }

    /// Mandara patch 13: recycle a texture slot only after its final atlas reference is gone.
    fn remove(&mut self, tile: AtlasTile) {
        let id = tile.texture_id;
        let Some(texture_slot) = self.storage[id.kind].textures.get_mut(id.index as usize) else {
            return;
        };

        if let Some(mut texture) = texture_slot.take() {
            texture.allocator.deallocate(tile.tile_id.into());
            texture.decrement_ref_count();
            if texture.is_unreferenced() {
                self.reclaim_pending = true;
                self.storage[id.kind]
                    .free_list
                    .push(texture.id.index as usize);
            } else {
                *texture_slot = Some(texture);
            }
        }
    }

    fn texture_bytes(&self, texture_id: AtlasTextureId) -> usize {
        self.storage.get(texture_id).map_or(0, WgpuAtlasTexture::byte_size)
    }
}

impl WgpuAtlasTextures {
    fn allocate(
        &mut self,
        size: Size<DevicePixels>,
        texture_kind: AtlasTextureKind,
        is_image: bool,
        there: Option<Arc<wgpu::Texture>>,
    ) -> Option<AtlasTile> {
        let max_texture_size = self.max_texture_size as i32;
        if size.width.0 <= 0
            || size.height.0 <= 0
            || size.width.0 > max_texture_size
            || size.height.0 > max_texture_size
        {
            return None;
        }
        let dedicated = is_dedicated_size(size);
        if !dedicated {
            let textures = &mut self.storage[texture_kind];

            if let Some(tile) = textures
                .iter_mut()
                .rev()
                .filter(|texture| texture.shares_page(is_image))
                .find_map(|texture| texture.allocate(size))
            {
                return Some(tile);
            }
        }

        let texture = self.push_texture(size, texture_kind, dedicated, is_image, there);
        texture.allocate(size)
    }

    fn push_texture(
        &mut self,
        min_size: Size<DevicePixels>,
        kind: AtlasTextureKind,
        dedicated: bool,
        is_image: bool,
        there: Option<Arc<wgpu::Texture>>,
    ) -> &mut WgpuAtlasTexture {
        let max_texture_size = self.max_texture_size as i32;
        let max_atlas_size = Size {
            width: DevicePixels(max_texture_size),
            height: DevicePixels(max_texture_size),
        };

        // Mandara patch: upstream gives every atlas texture 1024² (4 MiB for
        // color) per window and kind. Start at `INITIAL_ATLAS_EDGE_PX` and
        // double the edge with each further page of the same kind, up to
        // upstream's size, so a window with a few icons stays small.
        let live_textures = self.storage[kind]
            .textures
            .iter()
            .flatten()
            .filter(|texture| texture.shares_page(is_image))
            .count() as u32;
        let edge = (INITIAL_ATLAS_EDGE_PX << live_textures.min(ATLAS_EDGE_DOUBLINGS))
            .min(MAX_DEFAULT_ATLAS_EDGE_PX) as i32;
        let default_size = Size {
            width: DevicePixels(edge),
            height: DevicePixels(edge),
        };
        let size = if dedicated {
            min_size
        } else {
            min_size.max(&default_size).min(&max_atlas_size)
        };
        let format = match kind {
            AtlasTextureKind::Monochrome => wgpu::TextureFormat::R8Unorm,
            AtlasTextureKind::Subpixel | AtlasTextureKind::Polychrome => self.color_texture_format,
        };

        let texture = there.unwrap_or_else(|| Arc::new(self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("atlas"),
            size: wgpu::Extent3d {
                width: size.width.0 as u32,
                height: size.height.0 as u32,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        })));

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        let texture_list = &mut self.storage[kind];
        let index = texture_list.free_list.pop();
        let generation = self.next_texture_generation;
        self.next_texture_generation = self.next_texture_generation.wrapping_add(1);

        let atlas_texture = WgpuAtlasTexture {
            id: AtlasTextureId {
                index: index.unwrap_or(texture_list.textures.len()) as u32,
                kind,
            },
            generation,
            dedicated,
            is_image,
            allocator: AtlasAllocator::new(device_size_to_etagere(size)),
            format,
            texture,
            view,
            live_atlas_keys: 0,
        };

        if let Some(ix) = index {
            texture_list.textures[ix] = Some(atlas_texture);
            texture_list
                .textures
                .get_mut(ix)
                .and_then(|t| t.as_mut())
                .expect("texture must exist")
        } else {
            texture_list.textures.push(Some(atlas_texture));
            texture_list
                .textures
                .last_mut()
                .and_then(|t| t.as_mut())
                .expect("texture must exist")
        }
    }

    /// Mandara patch 13: queue writes copy into wgpu's staging memory.
    /// Native BGRA bytes stay borrowed; no upload-sized buffer is retained here.
    fn upload_texture(&mut self, id: AtlasTextureId, bounds: Bounds<DevicePixels>, bytes: &[u8]) {
        let Some(texture) = self.storage.get(id) else { return };
        let data = swizzle_upload_data(bytes, texture.format);
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture.texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x: bounds.origin.x.0 as u32, y: bounds.origin.y.0 as u32, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            &data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(bounds.size.width.0 as u32 * texture.bytes_per_pixel() as u32),
                rows_per_image: None,
            },
            wgpu::Extent3d { width: bounds.size.width.0 as u32, height: bounds.size.height.0 as u32, depth_or_array_layers: 1 },
        );
    }

}

#[derive(Default)]
struct WgpuAtlasStorage {
    monochrome_textures: AtlasTextureList<WgpuAtlasTexture>,
    subpixel_textures: AtlasTextureList<WgpuAtlasTexture>,
    polychrome_textures: AtlasTextureList<WgpuAtlasTexture>,
}

impl ops::Index<AtlasTextureKind> for WgpuAtlasStorage {
    type Output = AtlasTextureList<WgpuAtlasTexture>;
    fn index(&self, kind: AtlasTextureKind) -> &Self::Output {
        match kind {
            AtlasTextureKind::Monochrome => &self.monochrome_textures,
            AtlasTextureKind::Subpixel => &self.subpixel_textures,
            AtlasTextureKind::Polychrome => &self.polychrome_textures,
        }
    }
}

impl ops::IndexMut<AtlasTextureKind> for WgpuAtlasStorage {
    fn index_mut(&mut self, kind: AtlasTextureKind) -> &mut Self::Output {
        match kind {
            AtlasTextureKind::Monochrome => &mut self.monochrome_textures,
            AtlasTextureKind::Subpixel => &mut self.subpixel_textures,
            AtlasTextureKind::Polychrome => &mut self.polychrome_textures,
        }
    }
}

impl WgpuAtlasStorage {
    fn get(&self, id: AtlasTextureId) -> Option<&WgpuAtlasTexture> {
        self[id.kind]
            .textures
            .get(id.index as usize)
            .and_then(|t| t.as_ref())
    }

    fn has_live_textures(&self) -> bool {
        [&self.monochrome_textures, &self.subpixel_textures, &self.polychrome_textures]
            .into_iter()
            .any(|list| list.textures.iter().any(Option::is_some))
    }
}

struct WgpuAtlasTexture {
    id: AtlasTextureId,
    generation: u64,
    /// Holds one tile, of exactly its size.
    dedicated: bool,
    /// Holds images, not glyphs and icons: those last, and would keep a page
    /// whose images are gone.
    is_image: bool,
    allocator: AtlasAllocator,
    texture: Arc<wgpu::Texture>,
    view: wgpu::TextureView,
    format: wgpu::TextureFormat,
    live_atlas_keys: u32,
}

impl WgpuAtlasTexture {
    /// Whether tiles of this sort are packed into this texture.
    fn shares_page(&self, is_image: bool) -> bool {
        !self.dedicated && self.is_image == is_image
    }

    fn byte_size(&self) -> usize {
        self.texture.width() as usize
            * self.texture.height() as usize
            * usize::from(self.bytes_per_pixel())
    }

    fn allocate(&mut self, size: Size<DevicePixels>) -> Option<AtlasTile> {
        if !self.dedicated && self.live_atlas_keys >= MAX_PACKED_TILES_PER_TEXTURE {
            return None;
        }
        let allocation = self.allocator.allocate(device_size_to_etagere(size))?;
        let tile = AtlasTile {
            texture_id: self.id,
            tile_id: allocation.id.into(),
            padding: 0,
            bounds: Bounds {
                origin: etagere_point_to_device(allocation.rectangle.min),
                size,
            },
        };
        self.live_atlas_keys += 1;
        Some(tile)
    }

    fn bytes_per_pixel(&self) -> u8 {
        match self.format {
            wgpu::TextureFormat::R8Unorm => 1,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm => 4,
            _ => 4,
        }
    }

    fn decrement_ref_count(&mut self) {
        self.live_atlas_keys -= 1;
    }

    fn is_unreferenced(&self) -> bool {
        self.live_atlas_keys == 0
    }
}

/// Mandara patch 13: borrow native BGRA data; allocate only when the GPU format requires RGBA.
fn swizzle_upload_data(bytes: &[u8], format: wgpu::TextureFormat) -> Cow<'_, [u8]> {
    match format {
        wgpu::TextureFormat::Rgba8Unorm => {
            let mut data = bytes.to_vec();
            for pixel in data.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
            Cow::Owned(data)
        }
        _ => Cow::Borrowed(bytes),
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;
    use gpui::block_on;
    use gpui::{ImageId, RenderImageParams};
    use std::sync::Arc;

    fn test_device_and_queue() -> anyhow::Result<(Arc<wgpu::Device>, Arc<wgpu::Queue>)> {
        block_on(async {
            let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                backends: wgpu::Backends::all(),
                flags: wgpu::InstanceFlags::default(),
                backend_options: wgpu::BackendOptions::default(),
                memory_budget_thresholds: wgpu::MemoryBudgetThresholds::default(),
                display: None,
            });
            let adapter = instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::LowPower,
                    compatible_surface: None,
                    force_fallback_adapter: false,
                    apply_limit_buckets: false,
                })
                .await
                .map_err(|error| anyhow::anyhow!("failed to request adapter: {error}"))?;
            let (device, queue) = adapter
                .request_device(&wgpu::DeviceDescriptor {
                    label: Some("wgpu_atlas_test_device"),
                    required_features: wgpu::Features::empty(),
                    // Mandara patch 18: exercise the same limits as the renderer.
                    required_limits: crate::compatibility::required_limits(
                        adapter.get_info().backend,
                        &adapter.limits(),
                        adapter.get_downlevel_capabilities().flags,
                    ),
                    memory_hints: wgpu::MemoryHints::MemoryUsage,
                    trace: wgpu::Trace::Off,
                    experimental_features: wgpu::ExperimentalFeatures::disabled(),
                    default_queue: wgpu::QueueDescriptor::default(),
                })
                .await
                .map_err(|error| anyhow::anyhow!("failed to request device: {error}"))?;
            Ok((Arc::new(device), Arc::new(queue)))
        })
    }

    /// Mandara patch 13: a queued upload remains valid after its atlas entry is removed.
    #[test]
    fn removing_uploaded_texture_before_submission_is_safe() -> anyhow::Result<()> {
        let (device, queue) = test_device_and_queue()?;

        let atlas = WgpuAtlas::new(device.clone(), queue.clone(), wgpu::TextureFormat::Bgra8Unorm);
        let key = AtlasKey::Image(RenderImageParams {
            image_id: ImageId(1),
            frame_index: 0,
        });
        let size = Size {
            width: DevicePixels(1),
            height: DevicePixels(1),
        };
        let mut build = || Ok(Some((size, Cow::Owned(vec![0, 0, 0, 255]))));

        // Removal must stay safe while wgpu still owns a queued transfer.
        atlas
            .get_or_insert_with(key.clone(), &mut build)?
            .expect("tile should be created");
        atlas.remove(&key);
        atlas.before_frame();
        let submission = queue.submit([]);
        device.poll(wgpu::PollType::Wait { submission_index: Some(submission), timeout: Some(std::time::Duration::from_secs(30)) })?;
        Ok(())
    }

    #[test]
    fn remove_deallocates_tile_space_for_reuse() -> anyhow::Result<()> {
        let (device, queue) = test_device_and_queue()?;
        let atlas = WgpuAtlas::new(device, queue, wgpu::TextureFormat::Bgra8Unorm);

        // Mandara patch: sized relative to the (smaller) first atlas texture
        // so both still share it (upstream used 64 and 700 of 1024).
        let small = Size {
            width: DevicePixels(INITIAL_ATLAS_EDGE_PX as i32 / 16),
            height: DevicePixels(INITIAL_ATLAS_EDGE_PX as i32 / 16),
        };
        let big = Size {
            width: DevicePixels(INITIAL_ATLAS_EDGE_PX as i32 * 11 / 16),
            height: DevicePixels(INITIAL_ATLAS_EDGE_PX as i32 * 11 / 16),
        };

        let make_key = |image_id: usize| {
            AtlasKey::Image(RenderImageParams {
                image_id: ImageId(image_id),
                frame_index: 0,
            })
        };
        let insert = |key: AtlasKey, size: Size<DevicePixels>| {
            let byte_count = (size.width.0 as usize) * (size.height.0 as usize) * 4;
            atlas
                .get_or_insert_with(key, &mut || {
                    Ok(Some((size, Cow::Owned(vec![0u8; byte_count]))))
                })
                .expect("allocation should succeed")
                .expect("callback returns Some")
        };

        let keeper_key = make_key(1);
        let big_key_a = make_key(2);
        let big_key_b = make_key(3);

        let keeper_tile = insert(keeper_key, small);
        let tile_a = insert(big_key_a.clone(), big);
        assert_eq!(keeper_tile.texture_id, tile_a.texture_id);

        atlas.remove(&big_key_a);
        let tile_b = insert(big_key_b, big);
        assert_eq!(tile_b.texture_id, keeper_tile.texture_id);
        Ok(())
    }

    #[test]
    fn reused_texture_id_has_new_generation() -> anyhow::Result<()> {
        let (device, queue) = test_device_and_queue()?;
        let atlas = WgpuAtlas::new(device, queue, wgpu::TextureFormat::Bgra8Unorm);
        let size = Size {
            width: DevicePixels(700),
            height: DevicePixels(700),
        };
        let make_key = |image_id| {
            AtlasKey::Image(RenderImageParams {
                image_id: ImageId(image_id),
                frame_index: 0,
            })
        };
        let insert = |key: AtlasKey| {
            atlas
                .get_or_insert_with(key, &mut || {
                    Ok(Some((
                        size,
                        Cow::Owned(vec![0; size.width.0 as usize * size.height.0 as usize * 4]),
                    )))
                })
                .expect("allocation should succeed")
                .expect("callback returns Some")
        };

        let first_key = make_key(1);
        let first_tile = insert(first_key.clone());
        let first_generation = atlas
            .get_texture_info(first_tile.texture_id)
            .context("first texture should exist")?
            .generation;
        atlas.remove(&first_key);
        assert!(atlas.get_texture_info(first_tile.texture_id).is_none());

        let second_tile = insert(make_key(2));
        let second_generation = atlas
            .get_texture_info(second_tile.texture_id)
            .context("second texture should exist")?
            .generation;

        assert_eq!(second_tile.texture_id, first_tile.texture_id);
        assert_ne!(second_generation, first_generation);
        Ok(())
    }

    #[test]
    fn oversized_tiles_use_dedicated_exact_size_textures() -> anyhow::Result<()> {
        let (device, queue) = test_device_and_queue()?;
        let atlas = WgpuAtlas::new(device, queue, wgpu::TextureFormat::Bgra8Unorm);

        let wide = Size {
            width: DevicePixels(1400),
            height: DevicePixels(300),
        };
        let small = Size {
            width: DevicePixels(32),
            height: DevicePixels(32),
        };

        let wide_key = AtlasKey::Image(RenderImageParams {
            image_id: ImageId(1),
            frame_index: 0,
        });
        let small_key = AtlasKey::Image(RenderImageParams {
            image_id: ImageId(2),
            frame_index: 0,
        });

        let wide_tile = atlas
            .get_or_insert_with(wide_key.clone(), &mut || {
                Ok(Some((wide, Cow::Owned(vec![0u8; 1400 * 300 * 4]))))
            })?
            .context("wide tile should be allocated")?;
        let small_tile = atlas
            .get_or_insert_with(small_key, &mut || {
                Ok(Some((small, Cow::Owned(vec![0u8; 32 * 32 * 4]))))
            })?
            .context("small tile should be allocated")?;

        assert_ne!(wide_tile.texture_id, small_tile.texture_id);
        {
            let lock = atlas.0.lock();
            let wide_texture = lock
                .backend
                .storage
                .get(wide_tile.texture_id)
                .context("wide texture should exist")?;
            assert_eq!(wide_texture.texture.width(), 1400);
            assert_eq!(wide_texture.texture.height(), 300);
        }

        assert!(!atlas.reclaim_pending());
        atlas.remove(&wide_key);
        assert!(atlas.get_texture_info(wide_tile.texture_id).is_none());
        assert!(atlas.get_texture_info(small_tile.texture_id).is_some());
        // Whether or not the GPU was still at it, nothing stays pending.
        atlas.reclaim(true);
        assert!(!atlas.reclaim_pending());
        Ok(())
    }

    /// Mandara patch 36: windows showing one large picture share its texture,
    /// which goes with the last of them.
    #[test]
    fn windows_share_a_large_picture() -> anyhow::Result<()> {
        let (device, queue) = test_device_and_queue()?;
        let images = SharedImages::default();
        let atlas = || WgpuAtlas::sharing(device.clone(), queue.clone(), wgpu::TextureFormat::Bgra8Unorm, images.clone());
        let (one, two) = (atlas(), atlas());
        let image = RenderImageParams { image_id: ImageId(7), frame_index: 0 };
        let insert = |atlas: &WgpuAtlas, side: i32| -> anyhow::Result<Arc<wgpu::Texture>> {
            let size = Size { width: DevicePixels(side), height: DevicePixels(side) };
            let tile = atlas
                .get_or_insert_with(AtlasKey::Image(image), &mut || Ok(Some((size, Cow::Owned(vec![9; (side * side * 4) as usize])))))?
                .expect("a tile");
            Ok(atlas.0.lock().backend.storage.get(tile.texture_id).expect("its texture").texture.clone())
        };
        let (first, second) = (insert(&one, 600)?, insert(&two, 600)?);
        assert!(Arc::ptr_eq(&first, &second));
        drop((first, second));
        one.remove(&AtlasKey::Image(image));
        assert!(images.get(&image).is_some(), "the other window still shows it");
        two.remove(&AtlasKey::Image(image));
        assert!(images.get(&image).is_none());
        // Small ones are packed with others in each window's own pages.
        let (first, second) = (insert(&one, 32)?, insert(&two, 32)?);
        assert!(!Arc::ptr_eq(&first, &second));
        Ok(())
    }

    #[test]
    fn transient_and_small_keeper_cycles_do_not_fragment_pages() -> anyhow::Result<()> {
        let (device, queue) = test_device_and_queue()?;
        let atlas = WgpuAtlas::new(device, queue, wgpu::TextureFormat::Bgra8Unorm);

        let make_key = |image_id: usize| {
            AtlasKey::Image(RenderImageParams {
                image_id: ImageId(image_id),
                frame_index: 0,
            })
        };
        let insert = |key: AtlasKey, size: Size<DevicePixels>| {
            let byte_count = (size.width.0 as usize) * (size.height.0 as usize) * 4;
            atlas
                .get_or_insert_with(key, &mut || {
                    Ok(Some((size, Cow::Owned(vec![0u8; byte_count]))))
                })
                .expect("allocation should succeed")
                .expect("callback returns Some")
        };

        for (base_id, transient_side) in [(0usize, 1000i32), (100usize, 500i32)] {
            let transient_size = Size {
                width: DevicePixels(transient_side),
                height: DevicePixels(transient_side),
            };
            let keeper_size = Size {
                width: DevicePixels(8),
                height: DevicePixels(8),
            };
            for step in 0..17 {
                let transient_key = make_key(base_id + step * 2);
                let keeper_key = make_key(base_id + step * 2 + 1);
                insert(transient_key.clone(), transient_size);
                insert(keeper_key, keeper_size);
                atlas.remove(&transient_key);
            }
        }

        let live_polychrome_textures = atlas
            .0
            .lock()
            .backend
            .storage
            .polychrome_textures
            .textures
            .iter()
            .filter(|slot| slot.is_some())
            .count();
        assert_eq!(live_polychrome_textures, 1);
        Ok(())
    }

    #[test]
    fn images_never_share_a_page_with_glyphs_and_icons() -> anyhow::Result<()> {
        let (device, queue) = test_device_and_queue()?;
        let atlas = WgpuAtlas::new(device, queue, wgpu::TextureFormat::Bgra8Unorm);
        let small = Size { width: DevicePixels(32), height: DevicePixels(32) };
        let image = AtlasKey::Image(RenderImageParams { image_id: ImageId(1), frame_index: 0 });
        let emoji = AtlasKey::Glyph(gpui::RenderGlyphParams {
            font_id: gpui::FontId(0),
            glyph_id: gpui::GlyphId(1),
            font_size: gpui::px(16.),
            subpixel_variant: Default::default(),
            scale_factor: 1.,
            is_emoji: true,
            subpixel_rendering: false,
            dilation: 0,
        });
        let insert = |key: &AtlasKey| {
            atlas
                .get_or_insert_with(key.clone(), &mut || Ok(Some((small, Cow::Owned(vec![0; 32 * 32 * 4])))))?
                .context("the tile should be allocated")
        };
        let image_tile = insert(&image)?;
        let emoji_tile = insert(&emoji)?;
        assert_eq!(image_tile.texture_id.kind, emoji_tile.texture_id.kind);
        assert_ne!(image_tile.texture_id, emoji_tile.texture_id);
        // The first page of each sort is small.
        let page = (INITIAL_ATLAS_EDGE_PX * INITIAL_ATLAS_EDGE_PX * 4) as usize;
        assert_eq!(atlas.texture_bytes(image_tile.texture_id), page);
        assert_eq!(atlas.texture_bytes(emoji_tile.texture_id), page);
        // The image's page goes with it, whatever the glyphs do.
        atlas.remove(&image);
        assert!(atlas.get_texture_info(image_tile.texture_id).is_none());
        assert!(atlas.get_texture_info(emoji_tile.texture_id).is_some());
        Ok(())
    }

    #[test]
    fn tiny_tile_churn_does_not_overlap_live_tile() -> anyhow::Result<()> {
        let (device, queue) = test_device_and_queue()?;
        let atlas = WgpuAtlas::new(device, queue, wgpu::TextureFormat::Bgra8Unorm);

        // More than one page holds (`MAX_PACKED_TILES_PER_TEXTURE`).
        let total = MAX_PACKED_TILES_PER_TEXTURE as usize + 16;
        let tiny = Size {
            width: DevicePixels(1),
            height: DevicePixels(1),
        };
        let mut tiles = Vec::with_capacity(total);
        for index in 0..total {
            let key = AtlasKey::Image(RenderImageParams {
                image_id: ImageId(index + 1),
                frame_index: 0,
            });
            let tile = atlas
                .get_or_insert_with(key, &mut || {
                    Ok(Some((tiny, Cow::Borrowed(&[0u8, 0, 0, 255]))))
                })?
                .context("tiny tile should be allocated")?;
            tiles.push(tile);
        }

        let keeper_tile = *tiles.last().context("keeper tile should exist")?;
        for index in 0..(total - 1) {
            atlas.remove(&AtlasKey::Image(RenderImageParams {
                image_id: ImageId(index + 1),
                frame_index: 0,
            }));
        }

        let replacement = atlas
            .get_or_insert_with(
                AtlasKey::Image(RenderImageParams {
                    image_id: ImageId(total + 1),
                    frame_index: 0,
                }),
                &mut || Ok(Some((tiny, Cow::Borrowed(&[255u8, 0, 0, 255])))),
            )?
            .context("replacement tile should be allocated")?;

        if replacement.texture_id == keeper_tile.texture_id {
            assert_ne!(replacement.bounds.origin, keeper_tile.bounds.origin);
        }

        let total = 2_000usize;
        let mono_size = Size {
            width: DevicePixels(1),
            height: DevicePixels(8),
        };
        let mono_bytes = [255u8; 8];
        let mut mono_tiles = Vec::with_capacity(total);
        for index in 0..total {
            let key = AtlasKey::Svg(gpui::RenderSvgParams {
                path: gpui::SharedString::from(format!("g{index}")),
                size: mono_size,
            });
            let tile = atlas
                .get_or_insert_with(key, &mut || {
                    Ok(Some((mono_size, Cow::Borrowed(&mono_bytes))))
                })?
                .context("monochrome tile should be allocated")?;
            mono_tiles.push(tile);
        }

        let mono_keeper = *mono_tiles.last().context("mono keeper should exist")?;
        for index in 0..(total - 1) {
            atlas.remove(&AtlasKey::Svg(gpui::RenderSvgParams {
                path: gpui::SharedString::from(format!("g{index}")),
                size: mono_size,
            }));
        }

        let mono_replacement = atlas
            .get_or_insert_with(
                AtlasKey::Svg(gpui::RenderSvgParams {
                    path: gpui::SharedString::from("g_replacement"),
                    size: mono_size,
                }),
                &mut || Ok(Some((mono_size, Cow::Borrowed(&mono_bytes)))),
            )?
            .context("monochrome replacement should be allocated")?;

        if mono_replacement.texture_id == mono_keeper.texture_id {
            assert_ne!(mono_replacement.bounds.origin, mono_keeper.bounds.origin);
        }
        Ok(())
    }

    #[test]
    fn swizzle_upload_data_preserves_bgra_uploads() {
        let input = vec![0x10, 0x20, 0x30, 0x40];
        let data = swizzle_upload_data(&input, wgpu::TextureFormat::Bgra8Unorm);
        assert!(matches!(data, Cow::Borrowed(_)));
        assert_eq!(data.as_ptr(), input.as_ptr());
        assert_eq!(data.as_ref(), input);
    }

    #[test]
    fn swizzle_upload_data_converts_bgra_to_rgba() {
        let input = vec![0x10, 0x20, 0x30, 0x40, 0xAA, 0xBB, 0xCC, 0xDD];
        assert_eq!(
            swizzle_upload_data(&input, wgpu::TextureFormat::Rgba8Unorm).as_ref(),
            vec![0x30, 0x20, 0x10, 0x40, 0xCC, 0xBB, 0xAA, 0xDD]
        );
    }
}
