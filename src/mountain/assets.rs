//! The packed OBJ streams and camera views in Content/Overworld.

use std::io::{self, Read};
use std::path::{Path, PathBuf};

use super::{Camera, V3};
use crate::atlas::{Atlas, AtlasFormat, Image};
use crate::menu::open_atlas;
use crate::player::{Vec2, vec2};
use crate::runtime::Content;
use crate::save::CHAPTERS;
use crate::terrain::{Tag, parse_tags};

#[derive(Default)]
pub(super) struct Mesh {
    pub positions: Vec<V3>,
    pub faces: Vec<[(usize, Vec2); 3]>,
}

impl Mesh {
    fn load(folder: &Path, name: &str) -> Result<Self, String> {
        let path = folder.join(format!("{name}.obj.export"));
        std::fs::read(&path)
            .and_then(|bytes| Self::decode(&bytes))
            .map_err(|error| format!("{}: {error}", path.display()))
    }

    pub(super) fn decode(mut bytes: &[u8]) -> io::Result<Self> {
        fn word(bytes: &mut &[u8]) -> io::Result<[u8; 4]> {
            let mut field = [0; 4];
            bytes.read_exact(&mut field)?;
            Ok(field)
        }
        let count = |bytes: &mut &[u8]| word(bytes).map(|w| u32::from_le_bytes(w) as usize);
        let number = |bytes: &mut &[u8]| word(bytes).map(f32::from_le_bytes);
        let bad = || io::Error::from(io::ErrorKind::InvalidData);
        let mut positions = Vec::new();
        let mut coords = Vec::new();
        let mut faces = Vec::new();
        // Like ObjModel.Create, stop at the declared mesh count. Some shipped
        // exports have old bytes left beyond their final face.
        for _ in 0..count(&mut bytes)? {
            let mut length = 0;
            let mut shift = 0;
            loop {
                let (&byte, rest) = bytes.split_first().ok_or_else(bad)?;
                bytes = rest;
                length |= usize::from(byte & 127) << shift;
                if byte & 128 == 0 { break; }
                shift += 7;
                if shift > 28 { return Err(bad()); }
            }
            bytes = bytes.get(length..).ok_or_else(bad)?;
            for _ in 0..count(&mut bytes)? {
                positions.push(V3(number(&mut bytes)?, number(&mut bytes)?, number(&mut bytes)?));
            }
            for _ in 0..count(&mut bytes)? {
                // Both mountain pixel shaders use (u, 1-v).
                coords.push(vec2(number(&mut bytes)?, 1.0 - number(&mut bytes)?));
            }
            let corners = count(&mut bytes)?;
            if corners % 3 != 0 { return Err(bad()); }
            // Indices start at one and continue across mesh boundaries.
            let mut corner = || {
                let position = count(&mut bytes)?.checked_sub(1).ok_or_else(bad)?;
                let uv = count(&mut bytes)?.checked_sub(1).ok_or_else(bad)?;
                if position >= positions.len() { return Err(bad()); }
                Ok((position, *coords.get(uv).ok_or_else(bad)?))
            };
            for _ in 0..corners / 3 {
                faces.push([corner()?, corner()?, corner()?]);
            }
        }
        if faces.is_empty() { return Err(bad()); }
        Ok(Self { positions, faces })
    }
}

#[derive(Clone, Copy)]
pub(super) struct View {
    pub state: usize,
    pub idle: Camera,
    pub select: Camera,
    pub zoom: Camera,
    pub cursor: V3,
}

fn point(tag: &Tag, key: &str) -> Result<V3, String> {
    let source = tag.require(key)?;
    let bad = || format!("invalid {key} {source:?} on <{}>", tag.name);
    let mut fields = source.split(',');
    let mut next = || fields.next()?.trim().parse::<f32>().ok().filter(|v| v.is_finite());
    let value = V3(next().ok_or_else(bad)?, next().ok_or_else(bad)?, next().ok_or_else(bad)?);
    if fields.next().is_some() { return Err(bad()); }
    Ok(value)
}

pub(super) fn views(folder: &Path) -> Result<Vec<View>, String> {
    let path = folder.join("AreaViews.xml");
    let xml = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let tags = parse_tags(&xml)?;
    let mut tags = tags.iter();
    let mut expect = |name: &str| {
        tags.next().filter(|tag| tag.name == name)
            .ok_or_else(|| format!("expected <{name}> in AreaViews.xml"))
    };
    let camera = |tag: &Tag| {
        let position = point(tag, "position")?;
        let target = point(tag, "target")?;
        if position == target { return Err("empty viewing direction in AreaViews.xml".to_owned()); }
        Ok(Camera::new(position, target))
    };
    expect("Views")?;
    let mut views = vec![None; CHAPTERS.len()];
    for _ in 0..views.len() {
        let area = expect("Area")?;
        let index = |key: &str| area.require(key)?.parse::<usize>().map_err(|e| e.to_string());
        let id = index("id")?;
        let state = index("state")?;
        if id >= views.len() || views[id].is_some() || state > 3 {
            return Err(format!("invalid area {id} or state {state} in AreaViews.xml"));
        }
        views[id] = Some(View {
            state,
            idle: camera(expect("Idle")?)?,
            select: camera(expect("Select")?)?,
            zoom: camera(expect("Zoom")?)?,
            cursor: point(expect("Cursor")?, "position")?,
        });
    }
    Ok(views.into_iter().flatten().collect())
}

pub(super) struct State {
    pub terrain: Image,
    pub buildings: Image,
    pub sky: Image,
}

pub(crate) struct Art {
    pub(super) views: Vec<View>,
    pub(super) states: [State; 3],
    pub(super) terrain: Mesh,
    pub(super) buildings: Mesh,
    pub(super) wall: Mesh,
    pub(super) moon: Mesh,
    pub(super) bird: Mesh,
    pub(super) lunar: Image,
    pub(super) fog: Image,
    pub(super) space: Image,
    pub(super) stars: Image,
    pub(super) stream: Image,
    pub(super) snow: Image,
    pub(super) star: Image,
    pub(super) runs: [Vec<Image>; 2],
}

fn texture(atlas: &Atlas, name: &str) -> Result<Image, String> {
    let sprite = atlas.sprite(name).ok_or_else(|| format!("missing mountain texture {name:?}"))?;
    let page = atlas.load_texture(sprite.source).map_err(|e| e.to_string())?;
    if page.width == 0 || page.height == 0 { return Err(format!("empty mountain texture {name:?}")); }
    Ok(page)
}

/// Content/Overworld, or the same folder beside a symlinked Graphics directory.
fn overworld_folder(content: &Content) -> PathBuf {
    let direct = content.root().join("Overworld");
    if direct.is_dir() {
        return direct;
    }
    if let Ok(atlases) = std::fs::canonicalize(content.atlases()) {
        if let Some(sibling) = atlases.parent().and_then(|path| path.parent()).map(|root| root.join("Overworld")) {
            if sibling.is_dir() {
                return sibling;
            }
        }
    }
    direct
}

impl Art {
    pub(crate) fn load(content: &Content, overworld: &Atlas) -> Result<Self, String> {
        let folder = overworld_folder(content);
        let atlas = open_atlas(content, "Mountain", AtlasFormat::Loose)?;
        let state = |index: usize| Ok::<_, String>(State {
            terrain: texture(&atlas, &format!("mountain_{index}"))?,
            buildings: texture(&atlas, &format!("buildings_{index}"))?,
            sky: texture(&atlas, &format!("skybox_{index}"))?,
        });
        let frames = |prefix: &str| {
            let frames = atlas.frames(prefix).map(|sprite| texture(&atlas, &sprite.name))
                .collect::<Result<Vec<_>, _>>()?;
            if frames.is_empty() { return Err(format!("no mountain frames for {prefix}")); }
            Ok(frames)
        };
        // Only drawing uses the models. The camera goes by the views.
        let mesh = |name: &str| match atlas.has_pixels() {
            true => Mesh::load(&folder, name),
            false => Ok(Mesh::default()),
        };
        Ok(Self {
            views: views(&folder)?,
            terrain: mesh("mountain")?,
            buildings: mesh("buildings")?,
            wall: mesh("mountain_wall")?,
            moon: mesh("moon")?,
            bird: mesh("bird")?,
            states: [state(0)?, state(1)?, state(2)?],
            fog: texture(&atlas, "fog")?,
            lunar: texture(&atlas, "moon")?,
            space: texture(&atlas, "space")?,
            stars: texture(&atlas, "spacestars")?,
            stream: texture(&atlas, "starstream")?,
            snow: texture(overworld, "snow")?,
            star: texture(overworld, "star")?,
            runs: [frames("marker/runBackpack")?, frames("marker/runNoBackpack")?],
        })
    }

    #[cfg(test)]
    pub(crate) fn view_zoom_eye(&self, area: usize) -> (f32, f32, f32) {
        let eye = self.views[area].zoom.eye;
        (eye.0, eye.1, eye.2)
    }
}

/// The frames of `marker/Fall`, which `OverworldReflectionsFall`'s Maddy3D
/// plays. They live in the Mountain atlas like the chapter marker's runs.
pub(super) fn fall_frames(content: &Content) -> Result<Vec<Image>, String> {
    let atlas = open_atlas(content, "Mountain", AtlasFormat::Loose)?;
    let frames = atlas
        .frames("marker/Fall")
        .map(|sprite| texture(&atlas, &sprite.name))
        .collect::<Result<Vec<_>, _>>()?;
    if frames.is_empty() {
        return Err("no mountain frames for marker/Fall".to_owned());
    }
    Ok(frames)
}
