use futures_util::future::BoxFuture;

use crate::innertube::InnerTubeClient;
use crate::models::{HomeSection, Playlist, SearchResults, Track};
use crate::providers::{AccountSession, MusicProvider, ProviderKind};

#[derive(Clone)]
pub struct YouTubeMusicProvider {
    innertube: InnerTubeClient,
}

impl YouTubeMusicProvider {
    pub fn new(innertube: InnerTubeClient) -> Self {
        Self { innertube }
    }
}

impl MusicProvider for YouTubeMusicProvider {
    fn kind(&self) -> ProviderKind {
        ProviderKind::YouTubeMusic
    }

    fn check_account(&self) -> BoxFuture<'_, Result<AccountSession, String>> {
        Box::pin(async move {
            let acc = self
                .innertube
                .fetch_account_info()
                .await?
                .ok_or_else(|| "Sin sesión activa en YouTube Music".to_string())?;
            let plan_label = if !acc.plan_label.is_empty() {
                acc.plan_label.clone()
            } else if acc.is_premium {
                "Premium".to_string()
            } else {
                "Gratis".to_string()
            };
            Ok(AccountSession {
                provider: ProviderKind::YouTubeMusic,
                user_id: acc.handle.clone().unwrap_or_else(|| acc.name.clone()),
                display_name: acc.name,
                avatar_url: acc.avatar_url,
                is_premium: acc.is_premium,
                plan_label,
            })
        })
    }

    fn get_home(&self) -> BoxFuture<'_, Result<Vec<HomeSection>, String>> {
        Box::pin(async move {
            let feed = self.innertube.get_home(None, None).await?;
            Ok(feed.sections)
        })
    }

    fn get_user_playlists(&self) -> BoxFuture<'_, Result<Vec<Playlist>, String>> {
        Box::pin(async move {
            let lib = self.innertube.get_library().await?;
            let mut out = Vec::new();
            for item in lib.playlists.into_iter().take(24) {
                let id = item.browse_id.or(item.playlist_id).unwrap_or(item.id);
                if let Ok(pl) = self.innertube.get_playlist(&id, None).await {
                    out.push(pl);
                }
            }
            Ok(out)
        })
    }

    fn get_liked_tracks(&self) -> BoxFuture<'_, Result<Vec<Track>, String>> {
        Box::pin(async move {
            let pl = self.innertube.get_playlist("VLLM", None).await?;
            Ok(pl.tracks)
        })
    }

    fn get_playlist_tracks(&self, id: &str) -> BoxFuture<'_, Result<Vec<Track>, String>> {
        let pid = id.to_string();
        Box::pin(async move {
            let pl = self.innertube.get_playlist(&pid, None).await?;
            Ok(pl.tracks)
        })
    }

    fn search(&self, query: &str) -> BoxFuture<'_, Result<SearchResults, String>> {
        let q = query.to_string();
        Box::pin(async move { self.innertube.search(&q, None, None).await })
    }
}
