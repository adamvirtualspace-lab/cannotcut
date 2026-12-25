//! The viewer's GPU path: a picture's YUV planes go to the GPU as the decoder produced them and a
//! fragment shader turns them into RGB, so no pixel is converted on the CPU. The pictures at the
//! playhead are drawn one over another, each placed in the frame by its clip's transform.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::frame_view::FrameView;
use cannotcut_media::{Colors, Matrix};
use cannotcut_timeline::{Drawn, Framing, Plate, RGB_UNIFORMS, Reveal, shadow_offset};
use iced::advanced::widget::Tree;
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, renderer};
use iced::widget::shader::{self, Viewport};
use iced::{Element, Event, Length, Rectangle, Size, mouse, wgpu};

/// A 4x4 matrix and four vectors of four; see `Uniforms` in the shader.
const UNIFORM_FLOATS: usize = 84 + RGB_UNIFORMS + 8;
const UNIFORM_BYTES: usize = UNIFORM_FLOATS * size_of::<f32>();
/// The value 8-bit chroma samples take for "no colour", as sampled from a texture.
const NEUTRAL_CHROMA: f32 = 128.0 / 255.0;

/// A picture as 4:2:0 planes, drawn by the [`shader`](iced::widget::shader()) widget. Cheap to
/// clone.
#[derive(Clone)]
pub struct YuvPicture(Arc<Planes>);

struct Planes {
    /// Tells pictures apart, so each one is uploaded once.
    serial: u64,
    width: u32,
    height: u32,
    luma: Vec<u8>,
    /// A (Cb, Cr) pair per sample, half as wide and high as `luma`.
    chroma: Vec<u8>,
    /// How much of each pixel is seen, as big as `luma`; None when all of it is.
    alpha: Option<Arc<Vec<u8>>>,
    /// Tells `alpha` and `field` apart from others: words in another colour have the same.
    cover: u64,
    /// All in one colour, held as a shape's is.
    plain: bool,
    /// How far each pixel is from the edge of what it shows, in pixels, negative inside (see
    /// `signed_distances`): for the shadows and lines of words.
    field: Option<Arc<Vec<f32>>>,
    /// A shape the shader draws itself, and how opaque its colour is: `luma` and `chroma` are
    /// then its colour alone, two by two pixels, whatever `width` and `height` say.
    plate: Option<(Plate, f32)>,
    colors: Colors,
}

impl Planes {
    /// The size of its luma as held.
    fn held(&self) -> (u32, u32) {
        if self.plain { (2, 2) } else { (self.width, self.height) }
    }
}

fn next_serial() -> u64 {
    static NEXT_SERIAL: AtomicU64 = AtomicU64::new(0);
    NEXT_SERIAL.fetch_add(1, Ordering::Relaxed)
}

/// The luma and chroma of two by two pixels of a colour.
fn one_color([red, green, blue, _]: [u8; 4]) -> (Vec<u8>, Vec<u8>) {
    let (y, cb, cr) = cannotcut_export::to_yuv([red, green, blue]);
    (vec![y; 4], vec![cb, cr])
}

impl YuvPicture {
    /// A picture parts of which are see-through, by how much in `alpha`: a byte per pixel.
    pub fn with_alpha(
        width: u32,
        height: u32,
        luma: Vec<u8>,
        chroma: Vec<u8>,
        alpha: Option<Vec<u8>>,
        field: Option<Vec<f32>>,
        colors: Colors,
    ) -> Self {
        let serial = next_serial();
        Self(Arc::new(Planes {
            serial,
            width,
            height,
            luma,
            chroma,
            alpha: alpha.map(Arc::new),
            cover: serial,
            plain: false,
            field: field.map(Arc::new),
            plate: None,
            colors,
        }))
    }

    /// Words, all in one colour (gamma-encoded RGB): how much of each pixel they cover, and how
    /// far each is from their edge.
    pub fn words((width, height): (u32, u32), color: [u8; 4], alpha: Vec<u8>, field: Option<Vec<f32>>) -> Self {
        let serial = next_serial();
        let (luma, chroma) = one_color(color);
        Self(Arc::new(Planes {
            serial,
            width,
            height,
            luma,
            chroma,
            alpha: Some(Arc::new(alpha)),
            cover: serial,
            plain: true,
            field: field.map(Arc::new),
            plate: None,
            colors: Colors { matrix: Matrix::Bt709, full_range: false },
        }))
    }

    /// The same words in another colour, as opaque: next to nothing to draw or upload.
    pub fn recolored(&self, color: [u8; 4]) -> Self {
        let (luma, chroma) = one_color(color);
        let planes = &self.0;
        Self(Arc::new(Planes {
            serial: next_serial(),
            luma,
            chroma,
            alpha: planes.alpha.clone(),
            field: planes.field.clone(),
            ..**planes
        }))
    }

    /// A shape on a see-through picture of `width` by `height`, in one colour (gamma-encoded RGB
    /// and opacity). The shader draws it, so one of another size costs next to nothing.
    pub fn shape((width, height): (u32, u32), color: [u8; 4], plate: Plate) -> Self {
        let opacity = color[3];
        let (luma, chroma) = one_color(color);
        let serial = next_serial();
        Self(Arc::new(Planes {
            serial,
            width,
            height,
            luma,
            chroma,
            alpha: None,
            cover: serial,
            plain: true,
            field: None,
            plate: Some((plate, f32::from(opacity) / 255.0)),
            colors: Colors { matrix: Matrix::Bt709, full_range: false },
        }))
    }

    /// Its size in pixels.
    pub fn size(&self) -> (u32, u32) {
        (self.0.width, self.0.height)
    }
}

impl fmt::Debug for YuvPicture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let planes = &self.0;
        write!(
            f,
            "YuvPicture #{} ({}x{})",
            planes.serial, planes.width, planes.height
        )
    }
}

/// The pictures at the playhead, the bottom one first, each with where it sits in a frame of
/// `frame` pixels' shape. Cheap to clone.
#[derive(Clone, Debug)]
pub struct Composite {
    pub frame: (u32, u32),
    /// Where the frame is in the viewer.
    pub view: FrameView,
    pub layers: Vec<(YuvPicture, Framing, Reveal)>,
}

impl<Message> shader::Program<Message> for Composite {
    type State = ();
    type Primitive = Self;

    fn draw(&self, _state: &(), _cursor: mouse::Cursor, _bounds: Rectangle) -> Self {
        self.clone()
    }
}

impl shader::Primitive for Composite {
    type Pipeline = Pipeline;

    fn prepare(
        &self,
        pipeline: &mut Pipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        viewport: &Viewport,
    ) {
        let scale = viewport.scale_factor() as f32;
        let mut area = self.view.area(bounds.size(), self.frame) * scale;
        // Shown pixel for pixel it is put on whole ones, or each would be a blend of two.
        if (area.width - self.frame.0 as f32).abs() < 0.5 {
            let (left, top) = (bounds.x * scale, bounds.y * scale);
            area = Rectangle {
                x: (left + area.x).round() - left,
                y: (top + area.y).round() - top,
                width: self.frame.0 as f32,
                height: self.frame.1 as f32,
            };
        }
        let whole = Size::new((bounds.width * scale).max(1.0), (bounds.height * scale).max(1.0));
        let frame_share = [area.width / whole.width, area.height / whole.height];
        let frame_at = [area.center_x() / whole.width * 2.0 - 1.0, 1.0 - area.center_y() / whole.height * 2.0];
        let aspect = self.frame.0 as f32 / self.frame.1.max(1) as f32;
        // A pixel of the viewer, as a share of the frame's height there.
        let pixel = 1.0 / area.height.max(1.0);
        for (slot, (picture, framing, reveal)) in self.layers.iter().enumerate() {
            let corners = framing.corners(self.frame, (picture.0.width, picture.0.height)).0;
            let size = (picture.0.width, picture.0.height);
            let field = picture.0.field.is_some() || picture.0.plate.is_some();
            let placed = Placed {
                frame_share,
                frame_at,
                corners,
                opacity: framing.opacity() * reveal.fade,
                see_through: framing.2.see_through,
                // Without a shape, every point of the frame shows it.
                mask: reveal.mask.map_or([0.0; 4], |mask| {
                    let aspect = self.frame.0 as f32 / self.frame.1.max(1) as f32;
                    [mask.shape.number() as f32, mask.progress, mask.softness, aspect]
                }),
                travel: reveal.mask.map_or([0.0; 2], |mask| mask.travel),
                wash: reveal.wash.map_or([0.0; 4], |wash| {
                    let [red, green, blue] = wash.color;
                    [red, green, blue, wash.amount]
                }),
                grade: framing.1.uniforms(),
                style: style_uniforms(&framing.2, corners, size, field, aspect, pixel),
                grade_rgb: framing.1.rgb_uniforms(),
            };
            pipeline.load(device, queue, slot, &picture.0, placed);
        }
        pipeline.drawn = self.layers.len();
        // Pictures moved out of the frame are cut off at its edges, as they are in a film.
        // And at the viewer's, where it is looked at from closer by.
        let (left, top) = (bounds.x * scale, bounds.y * scale);
        let target = viewport.physical_size();
        let x = (left + area.x.max(0.0)).max(0.0).floor() as u32;
        let y = (top + area.y.max(0.0)).max(0.0).floor() as u32;
        let right = ((left + (area.x + area.width).min(whole.width)).ceil().max(0.0) as u32).min(target.width);
        let bottom = ((top + (area.y + area.height).min(whole.height)).ceil().max(0.0) as u32).min(target.height);
        pipeline.frame_area = (x < right && y < bottom).then_some((x, y, right - x, bottom - y));
    }

    fn draw(&self, pipeline: &Pipeline, render_pass: &mut wgpu::RenderPass<'_>) -> bool {
        let Some((x, y, width, height)) = pipeline.frame_area else {
            return true;
        };
        render_pass.set_scissor_rect(x, y, width, height);
        render_pass.set_pipeline(&pipeline.render);
        for slot in pipeline.slots.iter().take(pipeline.drawn) {
            render_pass.set_bind_group(0, &slot.bind_group, &[]);
            render_pass.draw(0..4, 0..1);
        }
        true
    }
}

/// Where a layer goes, worked out on the CPU for the shader.
struct Placed {
    /// The share of the viewer the frame covers once fitted inside it.
    frame_share: [f32; 2],
    /// Where its middle is, -1 to 1 across the viewer, y up.
    frame_at: [f32; 2],
    /// Where the picture's corners go: a 2x2 matrix, column by column, and an offset, taking a
    /// corner from -1 to 1 across the picture to -1 to 1 across the frame (y up).
    corners: [f32; 6],
    opacity: f32,
    /// What the picture leaves see-through is seen through; else all of it is seen.
    see_through: bool,
    /// The shape it shows in during a way in: its number, how far grown, its softness, and
    /// the frame's width over its height; then the way it travels (see `Mask`).
    mask: [f32; 4],
    travel: [f32; 2],
    /// A colour its own go towards, and how far.
    wash: [f32; 4],
    /// Its shadows and lines (see `style_uniforms`).
    style: [f32; 32],
    /// What works on RGB in its grade (see `Grade::rgb_uniforms`).
    grade_rgb: [f32; RGB_UNIFORMS],
    /// Its colour and filters, as `Grade::uniforms` gives them.
    grade: [f32; 8],
}

/// GPU state of the viewer. iced keeps one for all pictures, which is right while there is a
/// single viewer; a second one would need textures of its own.
pub struct Pipeline {
    render: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// The window's surface stores linear light, so the gamma that video RGB carries has to come
    /// off before writing to it.
    linear_target: bool,
    /// One for each layer drawn so far: made for the first picture in its place, and again
    /// when the picture size there changes.
    slots: Vec<Slot>,
    /// How many layers the latest composite has.
    drawn: usize,
    /// The frame's area on the target, in physical pixels: x, y, width, height.
    frame_area: Option<(u32, u32, u32, u32)>,
}

struct Slot {
    size: (u32, u32),
    luma: wgpu::Texture,
    chroma: wgpu::Texture,
    /// The picture's size when it has see-through parts, else a single texel, always white.
    alpha: wgpu::Texture,
    alpha_size: (u32, u32),
    see_through: bool,
    uniforms: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    /// Serial of the picture the textures hold.
    holds: Option<u64>,
    /// And of what covers how much of it.
    holds_cover: Option<u64>,
}

impl shader::Pipeline for Pipeline {
    fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cannotcut viewer"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture(1),
                texture(2),
                texture(4),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("cannotcut viewer"),
            source: wgpu::ShaderSource::Wgsl(include_str!("viewer.wgsl").into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cannotcut viewer"),
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let render = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("cannotcut viewer"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vertex"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..wgpu::PrimitiveState::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fragment"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    // A layer seen through shows what is under it.
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("cannotcut viewer"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..wgpu::SamplerDescriptor::default()
        });
        Self {
            render,
            layout,
            sampler,
            linear_target: format.is_srgb(),
            slots: Vec::new(),
            drawn: 0,
            frame_area: None,
        }
    }
}

impl Pipeline {
    /// Gets `picture` onto the GPU in layer `slot`, unless it is there already, and places it.
    fn load(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        slot: usize,
        picture: &Planes,
        placed: Placed,
    ) {
        let size = picture.held();
        let chroma_size = (size.0 / 2, size.1 / 2);
        let see_through = picture.alpha.is_some();
        // How much is seen, and how far from the edge of what is seen.
        let alpha_size = if see_through { (picture.width, picture.height) } else { (1, 1) };
        let fits = |held: &Slot| {
            held.size == size && held.see_through == see_through && held.alpha_size == alpha_size
        };
        if self.slots.get(slot).is_none_or(|held| !fits(held)) {
            let luma = plane_texture(device, wgpu::TextureFormat::R8Unorm, size);
            let chroma = plane_texture(device, wgpu::TextureFormat::Rg8Unorm, chroma_size);
            let alpha = plane_texture(device, wgpu::TextureFormat::Rg16Float, alpha_size);
            if !see_through {
                upload(queue, &alpha, &halves([(u8::MAX, 0.0)].into_iter()), 4, (1, 1));
            }
            let uniforms = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("cannotcut viewer"),
                size: UNIFORM_BYTES as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let view = |texture: &wgpu::Texture| {
                texture.create_view(&wgpu::TextureViewDescriptor::default())
            };
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("cannotcut viewer"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniforms.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&view(&luma)),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&view(&chroma)),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(&view(&alpha)),
                    },
                ],
            });
            let made = Slot {
                size,
                luma,
                chroma,
                alpha,
                alpha_size,
                see_through,
                uniforms,
                bind_group,
                holds: None,
                holds_cover: None,
            };
            if slot < self.slots.len() {
                self.slots[slot] = made;
            } else {
                self.slots.push(made);
            }
        }
        let held = &mut self.slots[slot];
        if held.holds != Some(picture.serial) {
            upload(queue, &held.luma, &picture.luma, size.0, size);
            // Two bytes per chroma sample, so a row is as long as a luma row.
            upload(queue, &held.chroma, &picture.chroma, size.0, chroma_size);
            if let Some(alpha) = picture.alpha.as_ref().filter(|_| held.holds_cover != Some(picture.cover)) {
                let seen = alpha.iter().copied();
                let pairs = match &picture.field {
                    Some(field) => halves(seen.zip(field.iter().copied())),
                    None => halves(seen.map(|seen| (seen, 0.0))),
                };
                upload(queue, &held.alpha, &pairs, alpha_size.0 * 4, alpha_size);
            }
            held.holds_cover = Some(picture.cover);
            held.holds = Some(picture.serial);
        }

        let mut uniforms = [0.0; UNIFORM_FLOATS];
        uniforms[..16].copy_from_slice(&to_rgb(picture.colors));
        uniforms[16..22].copy_from_slice(&placed.corners);
        uniforms[22..24].copy_from_slice(&placed.frame_share);
        uniforms[24] = placed.opacity;
        uniforms[25] = f32::from(u8::from(self.linear_target));
        uniforms[26] = f32::from(u8::from(!placed.see_through));
        uniforms[28..32].copy_from_slice(&placed.mask);
        uniforms[32..40].copy_from_slice(&placed.grade);
        // For blurring and sharpening: the picture's height over its width, and a pixel's size.
        let (width, height) = (picture.width.max(1) as f32, picture.height.max(1) as f32);
        uniforms[40..43].copy_from_slice(&[height / width, 1.0 / width, 1.0 / height]);
        uniforms[44..46].copy_from_slice(&placed.travel);
        uniforms[46..48].copy_from_slice(&placed.frame_at);
        uniforms[48..52].copy_from_slice(&placed.wash);
        uniforms[52..84].copy_from_slice(&placed.style);
        uniforms[84..84 + RGB_UNIFORMS].copy_from_slice(&placed.grade_rgb);
        if let Some((plate, opacity)) = picture.plate {
            let half = [plate.width * width / 2.0, plate.height * height / 2.0];
            let shape = &mut uniforms[84 + RGB_UNIFORMS..];
            shape[..4].copy_from_slice(&[half[0], half[1], 1.0, opacity]);
            shape[4..].copy_from_slice(&plate.round);
        }
        let mut bytes = [0; UNIFORM_BYTES];
        for (chunk, value) in bytes.chunks_exact_mut(size_of::<f32>()).zip(uniforms) {
            chunk.copy_from_slice(&value.to_ne_bytes());
        }
        queue.write_buffer(&held.uniforms, 0, &bytes);
    }
}

fn plane_texture(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    (width, height): (u32, u32),
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("cannotcut viewer plane"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

/// How much of each pixel is seen (a byte) and its distance from the edge, as pairs of 16-bit
/// floats for an `Rg16Float` texture.
fn halves(pairs: impl ExactSizeIterator<Item = (u8, f32)>) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(pairs.len() * 4);
    for (seen, distance) in pairs {
        bytes.extend_from_slice(&half(f32::from(seen) / 255.0).to_le_bytes());
        bytes.extend_from_slice(&half(distance).to_le_bytes());
    }
    bytes
}

/// A 32-bit float as a 16-bit one, rounded towards zero; out of range, the largest there is.
fn half(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    let mantissa = bits & 0x007f_ffff;
    if exponent <= 0 {
        if exponent < -10 {
            return sign;
        }
        return sign | ((mantissa | 0x0080_0000) >> (14 - exponent)) as u16;
    }
    if exponent >= 31 {
        return sign | 0x7bff;
    }
    sign | ((exponent as u16) << 10) | (mantissa >> 13) as u16
}

/// A layer's shadows and lines as the shader takes them: see `Uniforms` in `viewer.wgsl`.
/// `picture` is its size in pixels and `field` whether it has a distance field; `aspect` the
/// frame's width over its height, and `pixel` a pixel of the viewer as a share of its height.
fn style_uniforms(
    drawn: &Drawn,
    corners: [f32; 6],
    picture: (u32, u32),
    field: bool,
    aspect: f32,
    pixel: f32,
) -> [f32; 32] {
    let mut uniforms = [0.0; 32];
    if !drawn.is_on() {
        return uniforms;
    }
    let style = &drawn.style;
    let color = |rgb: [u8; 3]| rgb.map(|channel| f32::from(channel) / 255.0);
    let length = |x: f32, y: f32| ((x * aspect / 2.0).powi(2) + (y / 2.0).powi(2)).sqrt();
    let across = length(corners[0], corners[1]).max(1e-6);
    let up = length(corners[2], corners[3]).max(1e-6);
    let mut reach: f32 = 2.0 * pixel;
    let shadow = &style.shadow;
    if shadow.on && shadow.opacity > 0.0 {
        let [red, green, blue] = color(shadow.color);
        let [x, y] = shadow_offset(drawn.shadow_angle, shadow.distance, aspect);
        uniforms[0..8].copy_from_slice(&[red, green, blue, shadow.opacity, x, y, shadow.radius, shadow.blur]);
        reach = reach.max(shadow.distance + shadow.radius + shadow.blur + 2.0 * pixel);
    }
    let line = |line: &cannotcut_timeline::Line| {
        let [red, green, blue] = color(line.color);
        let seen = if line.on && line.width > 0.0 { line.opacity } else { 0.0 };
        [red, green, blue, seen]
    };
    uniforms[8..12].copy_from_slice(&line(&style.outline));
    uniforms[12..16].copy_from_slice(&line(&style.inner_line));
    if style.outline.on {
        reach = reach.max(style.outline.width + 2.0 * pixel);
    }
    let inner = &style.inner_shadow;
    if inner.on && inner.opacity > 0.0 {
        let [red, green, blue] = color(inner.color);
        let [x, y] = shadow_offset(drawn.inner_shadow_angle, inner.distance, aspect);
        uniforms[16..24].copy_from_slice(&[red, green, blue, inner.opacity, x, y, inner.radius, inner.blur]);
    }
    let field_pixel = if field {
        (2.0 * across / picture.0.max(1) as f32 * 2.0 * up / picture.1.max(1) as f32).sqrt()
    } else {
        0.0
    };
    uniforms[24..28].copy_from_slice(&[style.outline.width, style.inner_line.width, field_pixel, pixel]);
    // A slanted picture's corners stick out further than its sides: some room to spare.
    let room = 1.5;
    uniforms[28..32].copy_from_slice(&[room * reach / across, room * reach / up, aspect, 1.0]);
    uniforms
}

fn upload(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    rows: &[u8],
    bytes_per_row: u32,
    (width, height): (u32, u32),
) {
    queue.write_texture(
        texture.as_image_copy(),
        rows,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(bytes_per_row),
            rows_per_image: None,
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
}

/// The matrix taking (Y, Cb, Cr, 1), as sampled from 8-bit textures, to gamma-encoded RGB.
/// Column-major, as the shader reads it.
fn to_rgb(colors: Colors) -> [f32; 16] {
    let (red_weight, blue_weight) = match colors.matrix {
        Matrix::Bt601 => (0.299, 0.114),
        Matrix::Bt709 => (0.2126, 0.0722),
        Matrix::Bt2020 => (0.2627, 0.0593),
    };
    let green_weight = 1.0 - red_weight - blue_weight;
    // Limited range puts black at code 16 and white at 235, and spreads chroma over 16 to 240.
    let (luma_gain, chroma_gain, black) = if colors.full_range {
        (1.0, 1.0, 0.0)
    } else {
        (255.0 / 219.0, 255.0 / 224.0, 16.0 / 255.0)
    };
    let red_cr = 2.0 * (1.0 - red_weight) * chroma_gain;
    let blue_cb = 2.0 * (1.0 - blue_weight) * chroma_gain;
    let green_cb = -2.0 * blue_weight * (1.0 - blue_weight) / green_weight * chroma_gain;
    let green_cr = -2.0 * red_weight * (1.0 - red_weight) / green_weight * chroma_gain;
    let offset = -luma_gain * black;
    #[rustfmt::skip]
    let matrix = [
        luma_gain, luma_gain, luma_gain, 0.0,
        0.0, green_cb, blue_cb, 0.0,
        red_cr, green_cr, 0.0, 0.0,
        offset - red_cr * NEUTRAL_CHROMA,
        offset - (green_cb + green_cr) * NEUTRAL_CHROMA,
        offset - blue_cb * NEUTRAL_CHROMA,
        1.0,
    ];
    matrix
}

/// Finds out which of iced's renderers draws the window: only wgpu runs custom shaders, and iced
/// falls back to its software renderer when it finds no usable GPU. Takes no space; keep it in
/// the view until it has answered.
pub struct RendererProbe<Message> {
    on_answer: fn(bool) -> Message,
}

/// `on_answer` gets true when the window is drawn on the GPU.
pub fn renderer_probe<Message>(on_answer: fn(bool) -> Message) -> RendererProbe<Message> {
    RendererProbe { on_answer }
}

impl<Message, Theme> Widget<Message, Theme, iced::Renderer> for RendererProbe<Message> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Shrink)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        _limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(Size::ZERO)
    }

    fn draw(
        &self,
        _tree: &Tree,
        _renderer: &mut iced::Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
    }

    fn update(
        &mut self,
        _tree: &mut Tree,
        _event: &Event,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        // The renderer is only within reach while handling an event; the first one will do.
        shell.publish((self.on_answer)(matches!(
            renderer,
            iced::Renderer::Primary(_)
        )));
    }
}

impl<'a, Message: 'a, Theme> From<RendererProbe<Message>>
    for Element<'a, Message, Theme, iced::Renderer>
{
    fn from(probe: RendererProbe<Message>) -> Self {
        Element::new(probe)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn convert(colors: Colors, code: [u8; 3]) -> [f32; 3] {
        let matrix = to_rgb(colors);
        let sampled = [
            f32::from(code[0]) / 255.0,
            f32::from(code[1]) / 255.0,
            f32::from(code[2]) / 255.0,
            1.0,
        ];
        std::array::from_fn(|row| {
            (0..4)
                .map(|column| matrix[column * 4 + row] * sampled[column])
                .sum()
        })
    }

    fn assert_close(actual: [f32; 3], expected: [f32; 3]) {
        for (actual, expected) in actual.into_iter().zip(expected) {
            assert!((actual - expected).abs() < 0.01, "{actual} is not {expected}");
        }
    }

    #[test]
    fn limited_range_reaches_black_and_white() {
        for matrix in [Matrix::Bt601, Matrix::Bt709, Matrix::Bt2020] {
            let colors = Colors {
                matrix,
                full_range: false,
            };
            assert_close(convert(colors, [16, 128, 128]), [0.0; 3]);
            assert_close(convert(colors, [235, 128, 128]), [1.0; 3]);
        }
    }

    #[test]
    fn full_range_reaches_black_and_white() {
        let colors = Colors {
            matrix: Matrix::Bt709,
            full_range: true,
        };
        assert_close(convert(colors, [0, 128, 128]), [0.0; 3]);
        assert_close(convert(colors, [255, 128, 128]), [1.0; 3]);
    }

    #[test]
    fn primaries_come_out_pure() {
        let bt709 = Colors {
            matrix: Matrix::Bt709,
            full_range: false,
        };
        assert_close(convert(bt709, [63, 102, 240]), [1.0, 0.0, 0.0]);
        assert_close(convert(bt709, [32, 240, 118]), [0.0, 0.0, 1.0]);
        let bt601 = Colors {
            matrix: Matrix::Bt601,
            full_range: false,
        };
        assert_close(convert(bt601, [81, 90, 240]), [1.0, 0.0, 0.0]);
    }
}

#[cfg(test)]
mod shader_tests {
    #[test]
    fn the_shader_is_valid_wgsl() {
        let source = include_str!("viewer.wgsl");
        let module = naga::front::wgsl::parse_str(source)
            .unwrap_or_else(|error| panic!("{}", error.emit_to_string(source)));
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .unwrap_or_else(|error| panic!("{error:?}"));
    }
}

#[cfg(test)]
mod drawing_tests {
    use super::*;
    use cannotcut_timeline::{Edit, NewClip, Placement, Rate, Timeline, Title};
    use iced::futures::executor::block_on;

    const SIZE: (u32, u32) = (640, 360);

    /// A shape drawn on the GPU over nothing covers what it does in a film.
    #[test]
    fn the_shader_draws_shapes_as_a_film_has_them() {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) else {
            eprintln!("no GPU to try it on");
            return;
        };
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).unwrap();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut pipeline = <Pipeline as shader::Pipeline>::new(&device, &queue, format);
        for plate in [
            Plate { width: 0.5, height: 0.4, round: [0.0, 0.3, 1.0, 0.6] },
            Plate { width: 0.225, height: 0.4, round: [1.0; 4] },
            Plate { width: 1.0, height: 1.0, round: [0.0; 4] },
        ] {
            let title = Title { color: [255, 255, 255, 255], ..Title::shape(plate) };
            let wanted = cannotcut_export::draw_title(&title, SIZE).alpha;
            let mut timeline = Timeline::new("t", Rate::new(30, 1));
            let clip = NewClip::title(title.clone(), 30, Rate::new(30, 1));
            timeline.apply(&Edit::Place { track: 0, at: 0, clip, mode: Placement::Insert }).unwrap();
            let shot = timeline.shot_at(0).unwrap();
            let picture = YuvPicture::shape(SIZE, title.color, plate);
            let layers = vec![(picture, shot.framing.clone(), shot.reveal)];
            let composite = Composite { frame: SIZE, view: FrameView::FIT, layers };
            let drawn = draw(&composite, &mut pipeline, &device, &queue, format);
            for (at, wanted) in wanted.iter().enumerate() {
                // White over black: what is seen of it is its brightness.
                let off = i32::from(drawn[at * 4]) - i32::from(*wanted);
                let (x, y) = (at as u32 % SIZE.0, at as u32 / SIZE.0);
                assert!(off.abs() <= 6, "{plate:?} at {x}, {y}: {} not {wanted}", drawn[at * 4]);
            }
        }
    }

    /// Looked at from closer by and moved, the frame goes where the handles take it to be.
    #[test]
    fn a_zoomed_frame_is_drawn_where_it_is_said_to_be() {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) else {
            eprintln!("no GPU to try it on");
            return;
        };
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).unwrap();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut pipeline = <Pipeline as shader::Pipeline>::new(&device, &queue, format);
        let plate = Plate { width: 1.0, height: 1.0, round: [0.0; 4] };
        let title = Title { color: [255, 255, 255, 255], ..Title::shape(plate) };
        let mut timeline = Timeline::new("t", Rate::new(30, 1));
        let clip = NewClip::title(title.clone(), 30, Rate::new(30, 1));
        timeline.apply(&Edit::Place { track: 0, at: 0, clip, mode: Placement::Insert }).unwrap();
        let shot = timeline.shot_at(0).unwrap();
        let size = Size::new(SIZE.0 as f32, SIZE.1 as f32);
        let by = iced::Vector::new(200.0, 90.0);
        for zoom in [0.5, 2.0] {
            let middle = iced::Point::new(320.0, 180.0);
            let view = FrameView::FIT.zoomed(zoom, middle, size, SIZE).moved(by, size, SIZE);
            let area = view.area(size, SIZE);
            let layers = vec![(YuvPicture::shape(SIZE, title.color, plate), shot.framing.clone(), shot.reveal)];
            let drawn = draw(&Composite { frame: SIZE, view, layers }, &mut pipeline, &device, &queue, format);
            for (at, pixel) in drawn.chunks_exact(4).enumerate() {
                let (x, y) = ((at as u32 % SIZE.0) as f32 + 0.5, (at as u32 / SIZE.0) as f32 + 0.5);
                let out = [area.x - x, x - area.x - area.width, area.y - y, y - area.y - area.height];
                let out = out.into_iter().fold(f32::MIN, f32::max);
                // Clear of the edge, which can be blended.
                if out.abs() > 1.5 {
                    assert_eq!(pixel[0] > 128, out < 0.0, "zoom {zoom} at {x}, {y}");
                }
            }
        }
    }

    /// Words, and the same in another colour without their cover sent again.
    #[test]
    fn words_drawn_and_recoloured_cover_what_they_do_in_a_film() {
        let instance = wgpu::Instance::default();
        let Ok(adapter) = block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())) else {
            eprintln!("no GPU to try it on");
            return;
        };
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).unwrap();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut pipeline = <Pipeline as shader::Pipeline>::new(&device, &queue, format);
        let title = Title::new("HI");
        let mut timeline = Timeline::new("t", Rate::new(30, 1));
        let clip = NewClip::title(title.clone(), 30, Rate::new(30, 1));
        timeline.apply(&Edit::Place { track: 0, at: 0, clip, mode: Placement::Insert }).unwrap();
        let shot = timeline.shot_at(0).unwrap();
        let wanted = cannotcut_export::draw_title(&title, SIZE).alpha;
        let white = YuvPicture::words(SIZE, title.color, wanted.clone(), None);
        for (picture, ink) in [(white.clone(), [1.0, 1.0, 1.0]), (white.recolored([255, 0, 0, 255]), [1.0, 0.0, 0.0])] {
            let layers = vec![(picture, shot.framing.clone(), shot.reveal)];
            let drawn = draw(&Composite { frame: SIZE, view: FrameView::FIT, layers }, &mut pipeline, &device, &queue, format);
            for (pixel, wanted) in drawn.chunks_exact(4).zip(&wanted) {
                for (channel, ink) in pixel.iter().zip(ink) {
                    assert!((f32::from(*channel) - f32::from(*wanted) * ink).abs() <= 6.0, "{pixel:?} {wanted}");
                }
            }
        }
    }

    fn draw(
        composite: &Composite,
        pipeline: &mut Pipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
    ) -> Vec<u8> {
        let extent = wgpu::Extent3d { width: SIZE.0, height: SIZE.1, depth_or_array_layers: 1 };
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let bounds = Rectangle::with_size(Size::new(SIZE.0 as f32, SIZE.1 as f32));
        let viewport = Viewport::with_physical_size(Size::new(SIZE.0, SIZE.1), 1.0);
        shader::Primitive::prepare(composite, pipeline, device, queue, &bounds, &viewport);
        // 640 pixels of four bytes: rows are a whole number of 256 bytes, as copying asks.
        let row = SIZE.0 * 4;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(row * SIZE.1),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..wgpu::RenderPassDescriptor::default()
            });
            shader::Primitive::draw(composite, pipeline, &mut pass);
        }
        encoder.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: None,
                },
            },
            extent,
        );
        queue.submit([encoder.finish()]);
        buffer.slice(..).map_async(wgpu::MapMode::Read, |mapped| mapped.unwrap());
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        buffer.slice(..).get_mapped_range().to_vec()
    }
}
