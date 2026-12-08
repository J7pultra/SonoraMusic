use serde_json::Value;

use crate::models::{
    Album, AlbumRef, ArtistProfile, ArtistRef, Chip, HomeFeed, HomeSection, MediaItem, Playlist,
    SearchResults, SearchSuggestion, Track, UserAccount,
};

pub fn normalize_thumbnail_url(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.starts_with("//") {
        format!("https:{trimmed}")
    } else {
        trimmed.to_string()
    }
}

pub fn upgrade_thumbnail(url: &str, size: u32) -> String {
    let normalized = normalize_thumbnail_url(url);
    if normalized.contains("googleusercontent.com") || normalized.contains("ggpht.com") {
        if let Some(eq_idx) = normalized.rfind('=') {
            let base = &normalized[..eq_idx];
            return format!("{base}=w{size}-h{size}-l90-rj");
        }
    }
    normalized
}

pub fn pick_best_thumbnail(val: &Value, target_size: u32) -> String {
    let thumbs = val
        .get("thumbnails")
        .and_then(|v| v.as_array())
        .or_else(|| {
            val.get("musicThumbnailRenderer")
                .and_then(|r| r.get("thumbnail"))
                .and_then(|t| t.get("thumbnails"))
                .and_then(|v| v.as_array())
        })
        .or_else(|| {
            val.get("thumbnail")
                .and_then(|t| t.get("musicThumbnailRenderer"))
                .and_then(|r| r.get("thumbnail"))
                .and_then(|t| t.get("thumbnails"))
                .and_then(|v| v.as_array())
        })
        .or_else(|| {
            val.get("thumbnailRenderer")
                .and_then(|t| t.get("musicThumbnailRenderer"))
                .and_then(|r| r.get("thumbnail"))
                .and_then(|t| t.get("thumbnails"))
                .and_then(|v| v.as_array())
        })
        .or_else(|| {
            val.get("thumbnail")
                .and_then(|t| t.get("thumbnails"))
                .and_then(|v| v.as_array())
        });

    if let Some(arr) = thumbs {
        let best = arr.iter().max_by_key(|item| {
            let w = item.get("width").and_then(|v| v.as_u64()).unwrap_or(0);
            let h = item.get("height").and_then(|v| v.as_u64()).unwrap_or(0);
            w.max(h)
        });
        if let Some(item) = best {
            if let Some(url) = item.get("url").and_then(|u| u.as_str()) {
                return upgrade_thumbnail(url, target_size);
            }
        }
    }
    String::new()
}

pub fn extract_runs_text(val: &Value) -> String {
    if let Some(simple) = val.get("simpleText").and_then(|s| s.as_str()) {
        return simple.to_string();
    }
    if let Some(runs) = val.get("runs").and_then(|r| r.as_array()) {
        return runs
            .iter()
            .filter_map(|r| r.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join("");
    }
    String::new()
}

pub fn parse_duration_seconds(text: &str) -> Option<u64> {
    let parts: Vec<&str> = text.trim().split(':').collect();
    match parts.len() {
        2 => {
            let m: u64 = parts[0].parse().ok()?;
            let s: u64 = parts[1].parse().ok()?;
            Some(m * 60 + s)
        }
        3 => {
            let h: u64 = parts[0].parse().ok()?;
            let m: u64 = parts[1].parse().ok()?;
            let s: u64 = parts[2].parse().ok()?;
            Some(h * 3600 + m * 60 + s)
        }
        _ => None,
    }
}

fn looks_like_duration(text: &str) -> bool {
    let t = text.trim();
    !t.is_empty() && t.contains(':') && t.chars().all(|c| c.is_ascii_digit() || c == ':')
}

fn page_type_of_endpoint(nav: &Value) -> Option<&str> {
    nav.get("browseEndpoint")
        .and_then(|b| b.get("browseEndpointContextSupportedConfigs"))
        .and_then(|c| c.get("browseEndpointContextMusicConfig"))
        .and_then(|m| m.get("pageType"))
        .and_then(|p| p.as_str())
}

fn browse_id_of_endpoint(nav: &Value) -> Option<String> {
    nav.get("browseEndpoint")
        .and_then(|b| b.get("browseId"))
        .and_then(|id| id.as_str())
        .map(|s| s.to_string())
}

fn video_id_of_endpoint(nav: &Value) -> Option<String> {
    nav.get("watchEndpoint")
        .and_then(|w| w.get("videoId"))
        .and_then(|id| id.as_str())
        .map(|s| s.to_string())
}

fn playlist_id_of_endpoint(nav: &Value) -> Option<String> {
    nav.get("watchEndpoint")
        .and_then(|w| w.get("playlistId"))
        .and_then(|id| id.as_str())
        .map(|s| s.to_string())
        .or_else(|| {
            nav.get("watchPlaylistEndpoint")
                .and_then(|w| w.get("playlistId"))
                .and_then(|id| id.as_str())
                .map(|s| s.to_string())
        })
}

fn extract_artists_and_album_from_runs(
    runs: &[Value],
) -> (Vec<ArtistRef>, Option<AlbumRef>, Option<String>) {
    let mut artists = Vec::new();
    let mut album: Option<AlbumRef> = None;
    let mut duration: Option<String> = None;

    for run in runs {
        let text = match run.get("text").and_then(|t| t.as_str()) {
            Some(t) => t.trim(),
            None => continue,
        };
        if text.is_empty() || text == "•" || text == "·" || text == "," || text == "&" {
            continue;
        }
        if looks_like_duration(text) {
            duration = Some(text.to_string());
            continue;
        }

        if let Some(nav) = run.get("navigationEndpoint") {
            let page_type = page_type_of_endpoint(nav).unwrap_or("");
            let bid = browse_id_of_endpoint(nav);
            if page_type == "MUSIC_PAGE_TYPE_ALBUM" {
                album = Some(AlbumRef {
                    id: bid,
                    name: text.to_string(),
                });
            } else if page_type == "MUSIC_PAGE_TYPE_ARTIST"
                || page_type == "MUSIC_PAGE_TYPE_USER_CHANNEL"
                || bid.as_deref().is_some_and(|b| b.starts_with("UC"))
            {
                artists.push(ArtistRef {
                    id: bid,
                    name: text.to_string(),
                });
            }
        }
    }

    if artists.is_empty() {
        // Fallback: first non-type label before bullet if no explicit artist navigationEndpoint
        for run in runs {
            let text = match run.get("text").and_then(|t| t.as_str()) {
                Some(t) => t.trim(),
                None => continue,
            };
            if text.is_empty() || text == "•" || text == "·" || looks_like_duration(text) {
                continue;
            }
            let lower = text.to_lowercase();
            if matches!(
                lower.as_str(),
                "canción" | "song" | "video" | "álbum" | "album" | "sencillo" | "single" | "ep"
            ) {
                continue;
            }
            if lower.contains("reproducciones") || lower.contains("views") || lower.contains("plays") {
                continue;
            }
            artists.push(ArtistRef {
                id: None,
                name: text.to_string(),
            });
            break;
        }
    }

    (artists, album, duration)
}

fn check_explicit(val: &Value) -> bool {
    val.get("badges")
        .and_then(|b| b.as_array())
        .is_some_and(|badges| {
            badges.iter().any(|badge| {
                badge
                    .get("musicInlineBadgeRenderer")
                    .and_then(|r| r.get("icon"))
                    .and_then(|i| i.get("iconType"))
                    .and_then(|t| t.as_str())
                    == Some("MUSIC_EXPLICIT_BADGE")
            })
        })
}

fn extract_like_status(val: &Value) -> Option<String> {
    if let Some(menu_items) = val
        .get("menu")
        .and_then(|m| m.get("menuRenderer"))
        .and_then(|r| r.get("topLevelButtons"))
        .and_then(|b| b.as_array())
    {
        for btn in menu_items {
            if let Some(status) = btn
                .get("likeButtonRenderer")
                .and_then(|l| l.get("likeStatus"))
                .and_then(|s| s.as_str())
            {
                return Some(status.to_string());
            }
        }
    }
    None
}

pub fn parse_responsive_list_item(item: &Value) -> Option<Track> {
    let flex_cols = item.get("flexColumns").and_then(|c| c.as_array())?;
    let col0_runs = flex_cols
        .first()
        .and_then(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
        .and_then(|r| r.get("text"))
        .and_then(|t| t.get("runs"))
        .and_then(|r| r.as_array());

    let title = col0_runs
        .and_then(|runs| runs.first())
        .and_then(|r| r.get("text"))
        .and_then(|t| t.as_str())
        .map(|s| s.to_string())
        .or_else(|| {
            flex_cols
                .first()
                .and_then(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
                .and_then(|r| r.get("text"))
                .map(extract_runs_text)
        })?;

    if title.is_empty() {
        return None;
    }

    let col0_nav = col0_runs
        .and_then(|runs| runs.first())
        .and_then(|r| r.get("navigationEndpoint"));

    let video_id = item
        .get("playlistItemData")
        .and_then(|p| p.get("videoId"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .or_else(|| col0_nav.and_then(video_id_of_endpoint))
        .or_else(|| {
            item.get("overlay")
                .and_then(|o| o.get("musicItemThumbnailOverlayRenderer"))
                .and_then(|r| r.get("content"))
                .and_then(|c| c.get("musicPlayButtonRenderer"))
                .and_then(|p| p.get("playNavigationEndpoint"))
                .and_then(video_id_of_endpoint)
        })?;

    let set_video_id = item
        .get("playlistItemData")
        .and_then(|p| p.get("playlistSetVideoId"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    let playlist_id = col0_nav.and_then(playlist_id_of_endpoint);

    let mut all_secondary_runs = Vec::new();
    for col in flex_cols.iter().skip(1) {
        if let Some(runs) = col
            .get("musicResponsiveListItemFlexColumnRenderer")
            .and_then(|r| r.get("text"))
            .and_then(|t| t.get("runs"))
            .and_then(|r| r.as_array())
        {
            all_secondary_runs.extend(runs.iter().cloned());
        }
    }

    let (artists, album, mut duration_text) =
        extract_artists_and_album_from_runs(&all_secondary_runs);

    if duration_text.is_none() {
        if let Some(fixed_cols) = item.get("fixedColumns").and_then(|c| c.as_array()) {
            for col in fixed_cols {
                if let Some(text_val) = col
                    .get("musicResponsiveListItemFixedColumnRenderer")
                    .and_then(|r| r.get("text"))
                {
                    let txt = extract_runs_text(text_val);
                    if looks_like_duration(&txt) {
                        duration_text = Some(txt);
                        break;
                    }
                }
            }
        }
    }

    let duration_seconds = duration_text.as_deref().and_then(parse_duration_seconds);
    let thumbnail_url = pick_best_thumbnail(item, 544);

    Some(Track {
        id: video_id.clone(),
        title,
        artists,
        album,
        duration_seconds,
        duration_text,
        thumbnail_url,
        like_status: extract_like_status(item),
        set_video_id,
        playlist_id,
        is_explicit: check_explicit(item),
        provider_uri: video_id,
        ..Default::default()
    })
}

pub fn parse_responsive_media_item(item: &Value, default_type: Option<&str>) -> Option<MediaItem> {
    let nav = item.get("navigationEndpoint");
    let page_type = nav.and_then(page_type_of_endpoint).unwrap_or("");
    let browse_id = nav.and_then(browse_id_of_endpoint);

    let flex_cols = item.get("flexColumns").and_then(|c| c.as_array())?;
    let title = flex_cols
        .first()
        .and_then(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
        .and_then(|r| r.get("text"))
        .map(extract_runs_text)
        .unwrap_or_default();
    if title.is_empty() {
        return None;
    }

    let mut secondary_parts = Vec::new();
    let mut secondary_runs = Vec::new();
    for col in flex_cols.iter().skip(1) {
        if let Some(text_val) = col
            .get("musicResponsiveListItemFlexColumnRenderer")
            .and_then(|r| r.get("text"))
        {
            let t = extract_runs_text(text_val);
            if !t.is_empty() {
                secondary_parts.push(t);
            }
            if let Some(runs) = text_val.get("runs").and_then(|r| r.as_array()) {
                secondary_runs.extend(runs.iter().cloned());
            }
        }
    }

    let video_id = item
        .get("playlistItemData")
        .and_then(|p| p.get("videoId"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .or_else(|| {
            flex_cols
                .first()
                .and_then(|c| c.get("musicResponsiveListItemFlexColumnRenderer"))
                .and_then(|r| r.get("text"))
                .and_then(|t| t.get("runs"))
                .and_then(|r| r.as_array())
                .and_then(|r| r.first())
                .and_then(|r| r.get("navigationEndpoint"))
                .and_then(video_id_of_endpoint)
        });

    let item_type = if video_id.is_some() {
        "track"
    } else if page_type == "MUSIC_PAGE_TYPE_ALBUM"
        || browse_id.as_deref().is_some_and(|b| b.starts_with("MPREb"))
    {
        "album"
    } else if page_type == "MUSIC_PAGE_TYPE_ARTIST"
        || browse_id.as_deref().is_some_and(|b| b.starts_with("UC"))
    {
        "artist"
    } else if page_type == "MUSIC_PAGE_TYPE_PLAYLIST"
        || browse_id
            .as_deref()
            .is_some_and(|b| b.starts_with("VL") || b == "LM")
    {
        "playlist"
    } else {
        default_type.unwrap_or("playlist")
    };

    let (artists, album, duration_text) = extract_artists_and_album_from_runs(&secondary_runs);
    let duration_seconds = duration_text.as_deref().and_then(parse_duration_seconds);

    let id = video_id
        .clone()
        .or_else(|| browse_id.clone())
        .unwrap_or_else(|| title.clone());

    Some(MediaItem {
        id,
        title,
        subtitle: secondary_parts.join(" • "),
        thumbnail_url: pick_best_thumbnail(item, 544),
        item_type: item_type.to_string(),
        video_id,
        browse_id,
        playlist_id: nav.and_then(playlist_id_of_endpoint),
        artists,
        album,
        duration_seconds,
        duration_text,
    })
}

pub fn parse_two_row_item(item: &Value) -> Option<MediaItem> {
    let title = item.get("title").map(extract_runs_text)?;
    if title.is_empty() {
        return None;
    }

    let subtitle = item
        .get("subtitle")
        .map(extract_runs_text)
        .unwrap_or_default();
    let subtitle_runs = item
        .get("subtitle")
        .and_then(|s| s.get("runs"))
        .and_then(|r| r.as_array())
        .cloned()
        .unwrap_or_default();

    let nav = item
        .get("navigationEndpoint")
        .or_else(|| {
            item.get("title")
                .and_then(|t| t.get("runs"))
                .and_then(|r| r.as_array())
                .and_then(|r| r.first())
                .and_then(|r| r.get("navigationEndpoint"))
        });

    let video_id = nav.and_then(video_id_of_endpoint);
    let browse_id = nav.and_then(browse_id_of_endpoint);
    let playlist_id = nav.and_then(playlist_id_of_endpoint).or_else(|| {
        item.get("thumbnailOverlay")
            .and_then(|o| o.get("musicItemThumbnailOverlayRenderer"))
            .and_then(|r| r.get("content"))
            .and_then(|c| c.get("musicPlayButtonRenderer"))
            .and_then(|p| p.get("playNavigationEndpoint"))
            .and_then(playlist_id_of_endpoint)
    });

    let page_type = nav.and_then(page_type_of_endpoint).unwrap_or("");
    let item_type = if video_id.is_some() {
        "track"
    } else if page_type == "MUSIC_PAGE_TYPE_ALBUM"
        || browse_id.as_deref().is_some_and(|b| b.starts_with("MPREb"))
    {
        "album"
    } else if page_type == "MUSIC_PAGE_TYPE_ARTIST"
        || browse_id.as_deref().is_some_and(|b| b.starts_with("UC"))
    {
        "artist"
    } else {
        "playlist"
    };

    let (artists, album, duration_text) = extract_artists_and_album_from_runs(&subtitle_runs);
    let duration_seconds = duration_text.as_deref().and_then(parse_duration_seconds);

    let id = video_id
        .clone()
        .or_else(|| browse_id.clone())
        .or_else(|| playlist_id.clone())
        .unwrap_or_else(|| title.clone());

    Some(MediaItem {
        id,
        title,
        subtitle,
        thumbnail_url: pick_best_thumbnail(item, 544),
        item_type: item_type.to_string(),
        video_id,
        browse_id,
        playlist_id,
        artists,
        album,
        duration_seconds,
        duration_text,
    })
}

pub fn parse_account_menu(val: &Value) -> Option<UserAccount> {
    let actions = val.get("actions").and_then(|a| a.as_array())?;
    for action in actions {
        let header = action
            .get("openPopupAction")
            .and_then(|p| p.get("popup"))
            .and_then(|p| p.get("multiPageMenuRenderer"))
            .and_then(|m| m.get("header"))
            .and_then(|h| h.get("activeAccountHeaderRenderer"));

        if let Some(h) = header {
            let name = h
                .get("accountName")
                .map(extract_runs_text)
                .unwrap_or_else(|| "Usuario".to_string());
            let handle = h
                .get("channelHandle")
                .map(extract_runs_text)
                .filter(|s| !s.is_empty());
            let avatar_url = h
                .get("accountPhoto")
                .and_then(|p| p.get("thumbnails"))
                .and_then(|t| t.as_array())
                .and_then(|arr| arr.last())
                .and_then(|t| t.get("url"))
                .and_then(|u| u.as_str())
                .map(|s| s.to_string());

            let sections = action
                .get("openPopupAction")
                .and_then(|p| p.get("popup"))
                .and_then(|p| p.get("multiPageMenuRenderer"))
                .and_then(|m| m.get("sections"))
                .and_then(|s| s.as_array());

            let mut is_premium = false;
            if let Some(secs) = sections {
                let serialized = serde_json::to_string(secs).unwrap_or_default().to_lowercase();
                let confirmed_premium_marker = serialized.contains("youtube_music_monochrome")
                    || serialized.contains("paid_membership")
                    || serialized.contains("fepaid_memberships")
                    || serialized.contains("spmanage_purchases")
                    || serialized.contains("manage_membership")
                    || serialized.contains("tus beneficios")
                    || serialized.contains("beneficios de premium")
                    || serialized.contains("your premium benefits")
                    || serialized.contains("administrar membresía")
                    || serialized.contains("gestionar suscripción")
                    || serialized.contains("compras y suscripciones");
                let looks_like_upsell = serialized.contains("get music premium")
                    || serialized.contains("obtén music premium")
                    || serialized.contains("suscribirse a music premium")
                    || serialized.contains("suscríbete a music premium")
                    || serialized.contains("hazte premium")
                    || serialized.contains("join music premium")
                    || serialized.contains("get youtube premium")
                    || serialized.contains("obtén youtube premium")
                    || serialized.contains("try music premium")
                    || serialized.contains("pruébalo gratis")
                    || serialized.contains("spunlimited")
                    || serialized.contains("/music_premium");

                if confirmed_premium_marker
                    || (!looks_like_upsell
                        && (serialized.contains("music premium")
                            || serialized.contains("youtube premium")
                            || serialized.contains("music_premium")
                            || serialized.contains("suscripción")
                            || serialized.contains("membresía")))
                {
                    is_premium = true;
                }
            }

            return Some(UserAccount {
                name,
                handle,
                avatar_url,
                is_premium,
                plan_label: if is_premium {
                    "Premium".to_string()
                } else {
                    "Gratis".to_string()
                },
            });
        }
    }
    None
}

fn find_section_list_contents(val: &Value) -> Option<&Vec<Value>> {
    val.get("contents")
        .and_then(|c| c.get("singleColumnBrowseResultsRenderer"))
        .and_then(|s| s.get("tabs"))
        .and_then(|t| t.as_array())
        .and_then(|t| t.first())
        .and_then(|t| t.get("tabRenderer"))
        .and_then(|r| r.get("content"))
        .and_then(|c| c.get("sectionListRenderer"))
        .and_then(|s| s.get("contents"))
        .and_then(|c| c.as_array())
        .or_else(|| {
            val.get("continuationContents")
                .and_then(|c| c.get("sectionListContinuation"))
                .and_then(|s| s.get("contents"))
                .and_then(|c| c.as_array())
        })
}

fn extract_section_list_continuation(val: &Value) -> Option<String> {
    let conts = val
        .get("contents")
        .and_then(|c| c.get("singleColumnBrowseResultsRenderer"))
        .and_then(|s| s.get("tabs"))
        .and_then(|t| t.as_array())
        .and_then(|t| t.first())
        .and_then(|t| t.get("tabRenderer"))
        .and_then(|r| r.get("content"))
        .and_then(|c| c.get("sectionListRenderer"))
        .and_then(|s| s.get("continuations"))
        .and_then(|c| c.as_array())
        .or_else(|| {
            val.get("continuationContents")
                .and_then(|c| c.get("sectionListContinuation"))
                .and_then(|s| s.get("continuations"))
                .and_then(|c| c.as_array())
        })?;

    conts.first()
        .and_then(|c| c.get("nextContinuationData"))
        .and_then(|d| d.get("continuation"))
        .and_then(|s| s.as_str())
        .map(|s| s.to_string())
}

pub fn parse_home_response(val: &Value) -> HomeFeed {
    let mut chips = Vec::new();
    if let Some(chip_items) = val
        .get("contents")
        .and_then(|c| c.get("singleColumnBrowseResultsRenderer"))
        .and_then(|s| s.get("tabs"))
        .and_then(|t| t.as_array())
        .and_then(|t| t.first())
        .and_then(|t| t.get("tabRenderer"))
        .and_then(|r| r.get("content"))
        .and_then(|c| c.get("sectionListRenderer"))
        .and_then(|s| s.get("header"))
        .and_then(|h| h.get("chipCloudRenderer"))
        .and_then(|cc| cc.get("chips"))
        .and_then(|c| c.as_array())
    {
        for chip in chip_items {
            if let Some(cr) = chip.get("chipCloudChipRenderer") {
                let title = cr.get("text").map(extract_runs_text).unwrap_or_default();
                let params = cr
                    .get("navigationEndpoint")
                    .and_then(|n| n.get("browseEndpoint"))
                    .and_then(|b| b.get("params"))
                    .and_then(|p| p.as_str())
                    .unwrap_or("")
                    .to_string();
                if !title.is_empty() && !params.is_empty() {
                    chips.push(Chip { title, params });
                }
            }
        }
    }

    let mut sections = Vec::new();
    if let Some(contents) = find_section_list_contents(val) {
        for sec in contents {
            if let Some(carousel) = sec.get("musicCarouselShelfRenderer") {
                let header = carousel
                    .get("header")
                    .and_then(|h| h.get("musicCarouselShelfBasicHeaderRenderer"));
                let title = header
                    .and_then(|h| h.get("title"))
                    .map(extract_runs_text)
                    .unwrap_or_else(|| "Recomendado".to_string());
                let strapline = header
                    .and_then(|h| h.get("strapline"))
                    .map(extract_runs_text)
                    .filter(|s| !s.is_empty());

                let mut items = Vec::new();
                let mut is_quick_picks = false;
                if let Some(arr) = carousel.get("contents").and_then(|c| c.as_array()) {
                    for entry in arr {
                        if let Some(two_row) = entry.get("musicTwoRowItemRenderer") {
                            if let Some(m) = parse_two_row_item(two_row) {
                                items.push(m);
                            }
                        } else if let Some(list_item) = entry.get("musicResponsiveListItemRenderer")
                        {
                            is_quick_picks = true;
                            if let Some(m) = parse_responsive_media_item(list_item, Some("track")) {
                                items.push(m);
                            }
                        }
                    }
                }
                if !items.is_empty() {
                    sections.push(HomeSection {
                        title,
                        strapline,
                        items,
                        is_quick_picks,
                    });
                }
            } else if let Some(shelf) = sec.get("musicShelfRenderer") {
                let title = shelf
                    .get("title")
                    .map(extract_runs_text)
                    .unwrap_or_else(|| "Selecciones".to_string());
                let mut items = Vec::new();
                if let Some(arr) = shelf.get("contents").and_then(|c| c.as_array()) {
                    for entry in arr {
                        if let Some(list_item) = entry.get("musicResponsiveListItemRenderer") {
                            if let Some(m) = parse_responsive_media_item(list_item, Some("track")) {
                                items.push(m);
                            }
                        }
                    }
                }
                if !items.is_empty() {
                    sections.push(HomeSection {
                        title,
                        strapline: None,
                        items,
                        is_quick_picks: true,
                    });
                }
            }
        }
    }

    HomeFeed {
        sections,
        continuation: extract_section_list_continuation(val),
        chips,
    }
}

pub fn parse_search_suggestions(val: &Value) -> Vec<SearchSuggestion> {
    let mut out = Vec::new();
    if let Some(contents) = val.get("contents").and_then(|c| c.as_array()) {
        for sec in contents {
            if let Some(arr) = sec
                .get("searchSuggestionsSectionRenderer")
                .and_then(|s| s.get("contents"))
                .and_then(|c| c.as_array())
            {
                for item in arr {
                    if let Some(renderer) = item.get("searchSuggestionRenderer") {
                        let text = renderer
                            .get("suggestion")
                            .map(extract_runs_text)
                            .unwrap_or_default();
                        if !text.is_empty() {
                            out.push(SearchSuggestion {
                                text,
                                is_query: true,
                            });
                        }
                    } else if let Some(list_item) = item.get("musicResponsiveListItemRenderer") {
                        if let Some(m) = parse_responsive_media_item(list_item, Some("track")) {
                            out.push(SearchSuggestion {
                                text: m.title,
                                is_query: false,
                            });
                        }
                    }
                }
            }
        }
    }
    out
}

pub fn parse_search_response(val: &Value) -> SearchResults {
    let mut result = SearchResults {
        top_result: None,
        tracks: Vec::new(),
        albums: Vec::new(),
        artists: Vec::new(),
        playlists: Vec::new(),
        continuation: None,
    };

    let sections = val
        .get("contents")
        .and_then(|c| c.get("tabbedSearchResultsRenderer"))
        .and_then(|t| t.get("tabs"))
        .and_then(|t| t.as_array())
        .and_then(|t| t.first())
        .and_then(|t| t.get("tabRenderer"))
        .and_then(|r| r.get("content"))
        .and_then(|c| c.get("sectionListRenderer"))
        .and_then(|s| s.get("contents"))
        .and_then(|c| c.as_array());

    if let Some(secs) = sections {
        for sec in secs {
            if let Some(card) = sec.get("musicCardShelfRenderer") {
                let title = card.get("title").map(extract_runs_text).unwrap_or_default();
                let subtitle = card
                    .get("subtitle")
                    .map(extract_runs_text)
                    .unwrap_or_default();
                let subtitle_runs = card
                    .get("subtitle")
                    .and_then(|s| s.get("runs"))
                    .and_then(|r| r.as_array())
                    .cloned()
                    .unwrap_or_default();
                let nav = card
                    .get("title")
                    .and_then(|t| t.get("runs"))
                    .and_then(|r| r.as_array())
                    .and_then(|r| r.first())
                    .and_then(|r| r.get("navigationEndpoint"));
                let video_id = nav.and_then(video_id_of_endpoint).or_else(|| {
                    card.get("buttons")
                        .and_then(|b| b.as_array())
                        .and_then(|b| b.first())
                        .and_then(|b| b.get("buttonRenderer"))
                        .and_then(|r| r.get("command"))
                        .and_then(video_id_of_endpoint)
                });
                let browse_id = nav.and_then(browse_id_of_endpoint);
                let page_type = nav.and_then(page_type_of_endpoint).unwrap_or("");
                let item_type = if video_id.is_some() {
                    "track"
                } else if page_type == "MUSIC_PAGE_TYPE_ALBUM"
                    || browse_id.as_deref().is_some_and(|b| b.starts_with("MPREb"))
                {
                    "album"
                } else if page_type == "MUSIC_PAGE_TYPE_ARTIST"
                    || browse_id.as_deref().is_some_and(|b| b.starts_with("UC"))
                {
                    "artist"
                } else {
                    "playlist"
                };

                let (artists, album, duration_text) =
                    extract_artists_and_album_from_runs(&subtitle_runs);

                if !title.is_empty() {
                    result.top_result = Some(MediaItem {
                        id: video_id
                            .clone()
                            .or_else(|| browse_id.clone())
                            .unwrap_or_else(|| title.clone()),
                        title,
                        subtitle,
                        thumbnail_url: pick_best_thumbnail(card, 544),
                        item_type: item_type.to_string(),
                        video_id,
                        browse_id,
                        playlist_id: nav.and_then(playlist_id_of_endpoint),
                        artists,
                        album,
                        duration_seconds: duration_text.as_deref().and_then(parse_duration_seconds),
                        duration_text,
                    });
                }
            } else if let Some(shelf) = sec.get("musicShelfRenderer") {
                let shelf_title = shelf
                    .get("title")
                    .map(extract_runs_text)
                    .unwrap_or_default()
                    .to_lowercase();

                if result.continuation.is_none() {
                    result.continuation = shelf
                        .get("continuations")
                        .and_then(|c| c.as_array())
                        .and_then(|c| c.first())
                        .and_then(|c| c.get("nextContinuationData"))
                        .and_then(|d| d.get("continuation"))
                        .and_then(|s| s.as_str())
                        .map(|s| s.to_string());
                }

                if let Some(contents) = shelf.get("contents").and_then(|c| c.as_array()) {
                    for entry in contents {
                        if let Some(item) = entry.get("musicResponsiveListItemRenderer") {
                            if let Some(m) = parse_responsive_media_item(item, None) {
                                let effective_type = if shelf_title.contains("canciones")
                                    || shelf_title.contains("songs")
                                    || shelf_title.contains("videos")
                                {
                                    "track"
                                } else if shelf_title.contains("álbumes")
                                    || shelf_title.contains("albums")
                                {
                                    "album"
                                } else if shelf_title.contains("artistas")
                                    || shelf_title.contains("artists")
                                {
                                    "artist"
                                } else if shelf_title.contains("playlists")
                                    || shelf_title.contains("listas")
                                {
                                    "playlist"
                                } else {
                                    m.item_type.as_str()
                                };

                                match effective_type {
                                    "track" => {
                                        if let Some(t) = parse_responsive_list_item(item) {
                                            result.tracks.push(t);
                                        }
                                    }
                                    "album" => result.albums.push(m),
                                    "artist" => result.artists.push(m),
                                    _ => result.playlists.push(m),
                                }
                            }
                        }
                    }
                }
            }
        }
    } else if let Some(shelf_cont) = val
        .get("continuationContents")
        .and_then(|c| c.get("musicShelfContinuation"))
    {
        result.continuation = shelf_cont
            .get("continuations")
            .and_then(|c| c.as_array())
            .and_then(|c| c.first())
            .and_then(|c| c.get("nextContinuationData"))
            .and_then(|d| d.get("continuation"))
            .and_then(|s| s.as_str())
            .map(|s| s.to_string());

        if let Some(contents) = shelf_cont.get("contents").and_then(|c| c.as_array()) {
            for entry in contents {
                if let Some(item) = entry.get("musicResponsiveListItemRenderer") {
                    if let Some(t) = parse_responsive_list_item(item) {
                        result.tracks.push(t);
                    } else if let Some(m) = parse_responsive_media_item(item, None) {
                        match m.item_type.as_str() {
                            "album" => result.albums.push(m),
                            "artist" => result.artists.push(m),
                            _ => result.playlists.push(m),
                        }
                    }
                }
            }
        }
    }

    result
}

pub fn parse_library_section(val: &Value, default_type: &str) -> Vec<MediaItem> {
    let mut items = Vec::new();
    if let Some(contents) = find_section_list_contents(val) {
        for sec in contents {
            if let Some(grid) = sec.get("gridRenderer") {
                if let Some(arr) = grid.get("items").and_then(|i| i.as_array()) {
                    for entry in arr {
                        if let Some(two_row) = entry.get("musicTwoRowItemRenderer") {
                            if let Some(mut m) = parse_two_row_item(two_row) {
                                // Skip "New playlist" action card if it has no browseId
                                if m.browse_id.is_some() || m.playlist_id.is_some() {
                                    if m.item_type == "playlist" && default_type != "playlist" {
                                        m.item_type = default_type.to_string();
                                    }
                                    items.push(m);
                                }
                            }
                        }
                    }
                }
            } else if let Some(shelf) = sec.get("musicShelfRenderer") {
                if let Some(arr) = shelf.get("contents").and_then(|c| c.as_array()) {
                    for entry in arr {
                        if let Some(list_item) = entry.get("musicResponsiveListItemRenderer") {
                            if let Some(m) =
                                parse_responsive_media_item(list_item, Some(default_type))
                            {
                                items.push(m);
                            }
                        }
                    }
                }
            }
        }
    }
    items
}

fn find_two_column_header_and_contents(val: &Value) -> (Option<&Value>, Option<&Vec<Value>>) {
    if let Some(two_col) = val
        .get("contents")
        .and_then(|c| c.get("twoColumnBrowseResultsRenderer"))
    {
        let header = two_col
            .get("tabs")
            .and_then(|t| t.as_array())
            .and_then(|t| t.first())
            .and_then(|t| t.get("tabRenderer"))
            .and_then(|r| r.get("content"))
            .and_then(|c| c.get("sectionListRenderer"))
            .and_then(|s| s.get("contents"))
            .and_then(|c| c.as_array())
            .and_then(|c| c.first())
            .and_then(|c| {
                c.get("musicResponsiveHeaderRenderer")
                    .or_else(|| c.get("musicEditablePlaylistDetailHeaderRenderer").and_then(|e| e.get("header")).and_then(|h| h.get("musicResponsiveHeaderRenderer")))
            });

        let secondary = two_col
            .get("secondaryContents")
            .and_then(|s| s.get("sectionListRenderer"))
            .and_then(|s| s.get("contents"))
            .and_then(|c| c.as_array());

        return (header, secondary);
    }

    let header = val.get("header").and_then(|h| {
        h.get("musicDetailHeaderRenderer")
            .or_else(|| h.get("musicResponsiveHeaderRenderer"))
            .or_else(|| {
                h.get("musicEditablePlaylistDetailHeaderRenderer")
                    .and_then(|e| e.get("header"))
                    .and_then(|h| h.get("musicDetailHeaderRenderer").or_else(|| h.get("musicResponsiveHeaderRenderer")))
            })
    });
    let contents = find_section_list_contents(val);
    (header, contents)
}

pub fn parse_playlist_response(id: &str, val: &Value) -> Playlist {
    let (header_opt, sections_opt) = find_two_column_header_and_contents(val);

    let title = header_opt
        .and_then(|h| h.get("title"))
        .map(extract_runs_text)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Playlist".to_string());

    let author = header_opt
        .and_then(|h| {
            h.get("subtitle")
                .or_else(|| h.get("straplineTextOne"))
                .map(extract_runs_text)
        })
        .filter(|s| !s.is_empty());

    let description = header_opt
        .and_then(|h| {
            h.get("description")
                .and_then(|d| {
                    d.get("musicDescriptionShelfRenderer")
                        .and_then(|s| s.get("description"))
                        .or(Some(d))
                })
                .map(extract_runs_text)
        })
        .filter(|s| !s.is_empty());

    let duration_text = header_opt
        .and_then(|h| h.get("secondSubtitle").map(extract_runs_text))
        .filter(|s| !s.is_empty());

    let thumbnail_url = header_opt
        .map(|h| pick_best_thumbnail(h, 544))
        .unwrap_or_default();

    let mut tracks = Vec::new();
    let mut continuation = None;

    if let Some(secs) = sections_opt {
        for sec in secs {
            let shelf = sec
                .get("musicPlaylistShelfRenderer")
                .or_else(|| sec.get("musicShelfRenderer"));
            if let Some(s) = shelf {
                if continuation.is_none() {
                    continuation = s
                        .get("continuations")
                        .and_then(|c| c.as_array())
                        .and_then(|c| c.first())
                        .and_then(|c| c.get("nextContinuationData"))
                        .and_then(|d| d.get("continuation"))
                        .and_then(|v| v.as_str())
                        .map(|v| v.to_string());
                }
                if let Some(arr) = s.get("contents").and_then(|c| c.as_array()) {
                    for entry in arr {
                        if let Some(item) = entry.get("musicResponsiveListItemRenderer") {
                            if let Some(t) = parse_responsive_list_item(item) {
                                tracks.push(t);
                            }
                        }
                    }
                }
            }
        }
    } else if let Some(cont_shelf) = val
        .get("continuationContents")
        .and_then(|c| c.get("musicPlaylistShelfContinuation"))
    {
        continuation = cont_shelf
            .get("continuations")
            .and_then(|c| c.as_array())
            .and_then(|c| c.first())
            .and_then(|c| c.get("nextContinuationData"))
            .and_then(|d| d.get("continuation"))
            .and_then(|v| v.as_str())
            .map(|v| v.to_string());

        if let Some(arr) = cont_shelf.get("contents").and_then(|c| c.as_array()) {
            for entry in arr {
                if let Some(item) = entry.get("musicResponsiveListItemRenderer") {
                    if let Some(t) = parse_responsive_list_item(item) {
                        tracks.push(t);
                    }
                }
            }
        }
    }

    let thumb = if thumbnail_url.is_empty() {
        tracks
            .first()
            .map(|t| t.thumbnail_url.clone())
            .unwrap_or_default()
    } else {
        thumbnail_url
    };

    Playlist {
        id: id.to_string(),
        title,
        author,
        description,
        thumbnail_url: thumb,
        track_count: Some(tracks.len()),
        duration_text,
        tracks,
        continuation,
    }
}

pub fn parse_album_response(id: &str, val: &Value) -> Album {
    let (header_opt, sections_opt) = find_two_column_header_and_contents(val);

    let title = header_opt
        .and_then(|h| h.get("title"))
        .map(extract_runs_text)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Álbum".to_string());

    let mut artists = Vec::new();
    if let Some(h) = header_opt {
        let runs = h
            .get("straplineTextOne")
            .or_else(|| h.get("subtitle"))
            .and_then(|s| s.get("runs"))
            .and_then(|r| r.as_array());
        if let Some(r) = runs {
            let (parsed_artists, _, _) = extract_artists_and_album_from_runs(r);
            artists = parsed_artists;
        }
    }

    let year = header_opt
        .and_then(|h| h.get("subtitle"))
        .and_then(|s| s.get("runs"))
        .and_then(|r| r.as_array())
        .and_then(|runs| {
            runs.iter()
                .filter_map(|r| r.get("text").and_then(|t| t.as_str()))
                .find(|t| t.trim().len() == 4 && t.trim().chars().all(|c| c.is_ascii_digit()))
                .map(|s| s.trim().to_string())
        });

    let duration_text = header_opt
        .and_then(|h| h.get("secondSubtitle").map(extract_runs_text))
        .filter(|s| !s.is_empty());

    let description = header_opt
        .and_then(|h| {
            h.get("description")
                .and_then(|d| {
                    d.get("musicDescriptionShelfRenderer")
                        .and_then(|s| s.get("description"))
                        .or(Some(d))
                })
                .map(extract_runs_text)
        })
        .filter(|s| !s.is_empty());

    let thumbnail_url = header_opt
        .map(|h| pick_best_thumbnail(h, 544))
        .unwrap_or_default();

    let audio_playlist_id = header_opt
        .and_then(|h| h.get("buttons"))
        .and_then(|b| b.as_array())
        .and_then(|btns| {
            btns.iter().find_map(|b| {
                b.get("musicPlayButtonRenderer")
                    .and_then(|p| p.get("playNavigationEndpoint"))
                    .and_then(playlist_id_of_endpoint)
            })
        });

    let mut tracks = Vec::new();
    if let Some(secs) = sections_opt {
        for sec in secs {
            let shelf = sec
                .get("musicShelfRenderer")
                .or_else(|| sec.get("musicPlaylistShelfRenderer"));
            if let Some(s) = shelf {
                if let Some(arr) = s.get("contents").and_then(|c| c.as_array()) {
                    for entry in arr {
                        if let Some(item) = entry.get("musicResponsiveListItemRenderer") {
                            if let Some(mut t) = parse_responsive_list_item(item) {
                                if t.artists.is_empty() {
                                    t.artists = artists.clone();
                                }
                                if t.album.is_none() {
                                    t.album = Some(AlbumRef {
                                        id: Some(id.to_string()),
                                        name: title.clone(),
                                    });
                                }
                                if t.thumbnail_url.is_empty() {
                                    t.thumbnail_url = thumbnail_url.clone();
                                }
                                tracks.push(t);
                            }
                        }
                    }
                }
            }
        }
    }

    Album {
        id: id.to_string(),
        title,
        artists,
        year,
        thumbnail_url,
        track_count: Some(tracks.len()),
        duration_text,
        description,
        audio_playlist_id,
        tracks,
    }
}

pub fn parse_artist_response(id: &str, val: &Value) -> ArtistProfile {
    let header = val.get("header").and_then(|h| {
        h.get("musicImmersiveHeaderRenderer")
            .or_else(|| h.get("musicVisualHeaderRenderer"))
    });

    let name = header
        .and_then(|h| h.get("title"))
        .map(extract_runs_text)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Artista".to_string());

    let description = header
        .and_then(|h| h.get("description"))
        .map(extract_runs_text)
        .filter(|s| !s.is_empty());

    let thumbnail_url = header
        .map(|h| pick_best_thumbnail(h, 800))
        .unwrap_or_default();

    let subscribers = header
        .and_then(|h| {
            h.get("subscriptionButton")
                .and_then(|b| b.get("subscribeButtonRenderer"))
                .and_then(|r| r.get("subscriberCountText"))
                .map(extract_runs_text)
        })
        .filter(|s| !s.is_empty());

    let shuffle_playlist_id = header
        .and_then(|h| h.get("playButton"))
        .and_then(|b| b.get("buttonRenderer"))
        .and_then(|r| r.get("navigationEndpoint"))
        .and_then(playlist_id_of_endpoint);

    let radio_playlist_id = header
        .and_then(|h| h.get("startRadioButton"))
        .and_then(|b| b.get("buttonRenderer"))
        .and_then(|r| r.get("navigationEndpoint"))
        .and_then(playlist_id_of_endpoint);

    let mut top_songs = Vec::new();
    let mut songs_browse_id = None;
    let mut albums = Vec::new();
    let mut singles = Vec::new();
    let mut related_artists = Vec::new();

    if let Some(secs) = find_section_list_contents(val) {
        for sec in secs {
            if let Some(shelf) = sec.get("musicShelfRenderer") {
                if songs_browse_id.is_none() {
                    songs_browse_id = shelf
                        .get("bottomEndpoint")
                        .and_then(browse_id_of_endpoint);
                }
                if let Some(arr) = shelf.get("contents").and_then(|c| c.as_array()) {
                    for entry in arr {
                        if let Some(item) = entry.get("musicResponsiveListItemRenderer") {
                            if let Some(t) = parse_responsive_list_item(item) {
                                top_songs.push(t);
                            }
                        }
                    }
                }
            } else if let Some(carousel) = sec.get("musicCarouselShelfRenderer") {
                let sec_title = carousel
                    .get("header")
                    .and_then(|h| h.get("musicCarouselShelfBasicHeaderRenderer"))
                    .and_then(|h| h.get("title"))
                    .map(extract_runs_text)
                    .unwrap_or_default()
                    .to_lowercase();

                if let Some(arr) = carousel.get("contents").and_then(|c| c.as_array()) {
                    for entry in arr {
                        if let Some(two_row) = entry.get("musicTwoRowItemRenderer") {
                            if let Some(m) = parse_two_row_item(two_row) {
                                if sec_title.contains("sencillo") || sec_title.contains("single") {
                                    singles.push(m);
                                } else if sec_title.contains("álbum") || sec_title.contains("album")
                                {
                                    albums.push(m);
                                } else if sec_title.contains("similar")
                                    || sec_title.contains("fan")
                                    || sec_title.contains("artista")
                                    || m.item_type == "artist"
                                {
                                    related_artists.push(m);
                                } else {
                                    albums.push(m);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    ArtistProfile {
        id: id.to_string(),
        name,
        description,
        thumbnail_url,
        subscribers,
        shuffle_playlist_id,
        radio_playlist_id,
        top_songs,
        songs_browse_id,
        albums,
        singles,
        related_artists,
    }
}

pub fn parse_next_response(val: &Value) -> (Vec<Track>, Option<String>) {
    let mut tracks = Vec::new();
    let mut lyrics_browse_id = None;

    let watch_next = val
        .get("contents")
        .and_then(|c| c.get("singleColumnMusicWatchNextResultsRenderer"))
        .and_then(|w| w.get("tabbedRenderer"))
        .and_then(|t| t.get("watchNextTabbedResultsRenderer"));

    if let Some(tabs) = watch_next.and_then(|w| w.get("tabs")).and_then(|t| t.as_array()) {
        for tab in tabs {
            if let Some(tr) = tab.get("tabRenderer") {
                if let Some(bid) = tr
                    .get("endpoint")
                    .and_then(browse_id_of_endpoint)
                    .filter(|id| id.starts_with("MPLYt"))
                {
                    lyrics_browse_id = Some(bid);
                }

                if let Some(contents) = tr
                    .get("content")
                    .and_then(|c| c.get("musicQueueRenderer"))
                    .and_then(|q| q.get("content"))
                    .and_then(|c| c.get("playlistPanelRenderer"))
                    .and_then(|p| p.get("contents"))
                    .and_then(|c| c.as_array())
                {
                    for entry in contents {
                        let renderer = entry.get("playlistPanelVideoRenderer").or_else(|| {
                            entry
                                .get("playlistPanelVideoWrapperRenderer")
                                .and_then(|w| w.get("primaryRenderer"))
                                .and_then(|p| p.get("playlistPanelVideoRenderer"))
                        });
                        if let Some(r) = renderer {
                            if let Some(t) = parse_playlist_panel_video(r) {
                                tracks.push(t);
                            }
                        }
                    }
                }
            }
        }
    }

    (tracks, lyrics_browse_id)
}

fn parse_playlist_panel_video(r: &Value) -> Option<Track> {
    let video_id = r.get("videoId").and_then(|v| v.as_str())?.to_string();
    let title = r.get("title").map(extract_runs_text)?;
    let runs = r
        .get("longBylineText")
        .or_else(|| r.get("shortBylineText"))
        .and_then(|b| b.get("runs"))
        .and_then(|a| a.as_array())
        .cloned()
        .unwrap_or_default();

    let (artists, album, _) = extract_artists_and_album_from_runs(&runs);
    let duration_text = r
        .get("lengthText")
        .map(extract_runs_text)
        .filter(|s| !s.is_empty());
    let duration_seconds = duration_text.as_deref().and_then(parse_duration_seconds);

    Some(Track {
        id: video_id,
        title,
        artists,
        album,
        duration_seconds,
        duration_text,
        thumbnail_url: pick_best_thumbnail(r, 544),
        like_status: extract_like_status(r),
        set_video_id: r
            .get("playlistSetVideoId")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        playlist_id: r
            .get("navigationEndpoint")
            .and_then(playlist_id_of_endpoint),
        is_explicit: check_explicit(r),
        provider_uri: r.get("videoId").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample_menu(item: Value) -> Value {
        json!({
            "actions": [{
                "openPopupAction": {
                    "popup": {
                        "multiPageMenuRenderer": {
                            "header": {
                                "activeAccountHeaderRenderer": {
                                    "accountName": { "runs": [{ "text": "Huam" }] },
                                    "channelHandle": { "runs": [{ "text": "@Huam7" }] }
                                }
                            },
                            "sections": [{
                                "multiPageMenuSectionRenderer": {
                                    "items": [item]
                                }
                            }]
                        }
                    }
                }
            }]
        })
    }

    #[test]
    fn account_menu_rejects_spanish_upsell_and_detects_premium_benefits() {
        let upsell = sample_menu(json!({
            "compactLinkRenderer": {
                "icon": { "iconType": "UNLIMITED" },
                "title": { "runs": [{ "text": "Suscribirse a Music Premium" }] },
                "navigationEndpoint": {
                    "browseEndpoint": { "browseId": "SPunlimited", "canonicalBaseUrl": "/music_premium" }
                }
            }
        }));
        let acc_free = parse_account_menu(&upsell).expect("account");
        assert!(!acc_free.is_premium);
        assert_eq!(acc_free.plan_label, "Gratis");

        let paid = sample_menu(json!({
            "compactLinkRenderer": {
                "icon": { "iconType": "YOUTUBE_MUSIC_MONOCHROME" },
                "title": { "runs": [{ "text": "Tus beneficios de Premium" }] },
                "navigationEndpoint": {
                    "browseEndpoint": { "browseId": "FEpaid_memberships" }
                }
            }
        }));
        let acc_prem = parse_account_menu(&paid).expect("account");
        assert!(acc_prem.is_premium);
        assert_eq!(acc_prem.plan_label, "Premium");
    }
}
