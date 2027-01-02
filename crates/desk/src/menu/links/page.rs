//! Translate a WebKit hit into the same file actions as a picture in the
//! conversation. The selected words, outer link and image are independent.
use super::{Asset, Leads, Model, places, tr, waiting};
use gpui::{App, AppContext as _, Entity, Pixels, Point, Window};
use papers::export;
use std::path::{Path, PathBuf};

fn png_name(address: &str) -> String {
    let name = places::resource_name(address).filter(|name| export::valid_name(name));
    let name = name.as_deref().unwrap_or("image");
    let stem = Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("image");
    format!("{stem}.png")
}

pub(crate) fn page(
    model: &Entity<Model>,
    mut current: Asset,
    hit: &web::Hit,
    at: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let link = places::leads(&hit.link).filter(|_| !hit.link.is_empty());
    let media = places::leads(&hit.media).filter(|_| !hit.media.is_empty());
    let selected = (!hit.selected.is_empty()).then(|| hit.selected.clone());
    let mut asset = Asset {
        from: Some(super::Tab::Files),
        selected,
        quote_chat: model.read(cx).desk.page.chat().map(str::to_owned),
        ..Default::default()
    };
    if hit.image && !matches!(media, Some(Leads::File(_))) {
        if let Some(Leads::Page(url)) = media {
            asset.resource = Some(url);
        }
        if let Some(pixels) = &hit.pixels {
            let name = png_name(&hit.media);
            // Give the system picker a starting folder. The pixels have no
            // file of their own and never offer actions on this location.
            let name_in_folder = Path::new(&current.place.path).with_file_name(&name);
            asset.place.path = name_in_folder.to_string_lossy().into_owned();
            asset.suggested = Some(name);
            asset.pixels = Some(pixels.clone());
        } else if asset.resource.is_none() {
            model.update(cx, |m, cx| {
                m.say(tr::COULDNT_GET_THE_IMAGE.get().into(), cx)
            });
        }
        if link.is_some() {
            asset.link = Some(hit.link.clone());
        }
        asset.menu(model, at, window, cx);
        return;
    }
    let is_media = matches!(media, Some(Leads::File(_)));
    let destination = if is_media {
        media
    } else {
        link.clone().or(media)
    };
    match destination {
        Some(Leads::File(place)) => {
            if is_media {
                if link.is_some() {
                    asset.link = Some(hit.link.clone());
                }
                if papers::kind(Path::new(&place.path)) == Some(papers::Kind::Video) {
                    asset.frame = hit.frame;
                }
            }
            if current.place.path == place.path && place.line.is_none() && place.suffix.is_empty() {
                current.from = asset.from;
                current.selected = asset.selected;
                current.quote_chat = asset.quote_chat;
                current.link = asset.link;
                current.frame = asset.frame;
                current.menu(model, at, window, cx);
                return;
            }
            asset.place = place;
            asset.linked = true;
            let path = PathBuf::from(&asset.place.path);
            let task = cx.background_spawn(async move { papers::stands(&path) });
            waiting(model, at, window, cx, task, move |kind, model| {
                asset.folder = kind == Some(true);
                asset.gone = kind.is_none();
                asset.lines(model)
            });
        }
        Some(Leads::Page(url) | Leads::Out(url)) => {
            asset.link = Some(url);
            asset.menu(model, at, window, cx);
        }
        None => {
            current.selected = asset.selected;
            current.quote_chat = asset.quote_chat;
            current.menu(model, at, window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inline_pixels_get_a_leaf_name_and_their_true_extension() {
        for (src, want) in [
            ("https://shop.example/tea%20cup.jpeg?id=20#x", "tea cup.png"),
            ("https://shop.example/../a%2fb.svg", "image.png"),
            ("https://shop.example/", "image.png"),
            ("https://shop.example", "image.png"),
            ("", "image.png"),
        ] {
            assert_eq!(png_name(src), want);
        }
    }
}
