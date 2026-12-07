import { useEffect, useState } from "react";
import { Music } from "lucide-react";
import { useOfflineStore } from "../store/useOfflineStore";

interface TrackCoverProps {
  src?: string | null;
  videoId?: string | null;
  alt: string;
  size?: "sm" | "md" | "lg";
  className?: string;
  iconClassName?: string;
}

export function resizeCoverUrl(rawUrl: string, size: "sm" | "md" | "lg"): string {
  if (!rawUrl || size === "lg") return rawUrl;
  const px = size === "sm" ? 226 : 400;

  // YouTube / Googleusercontent dynamic sizing (=w1200-h1200-...)
  if (rawUrl.includes("googleusercontent.com") || rawUrl.includes("ggpht.com")) {
    return rawUrl.replace(/=w\d+-h\d+[^&?\s]*/i, `=w${px}-h${px}-l90-rj`);
  }
  // YouTube i.ytimg.com thumbnails
  if (rawUrl.includes("i.ytimg.com/vi/")) {
    return rawUrl
      .replace(/\/maxresdefault\.jpg/i, "/hqdefault.jpg")
      .replace(/\/sddefault\.jpg/i, "/hqdefault.jpg");
  }
  // Apple Music mzstatic artwork
  if (rawUrl.includes("mzstatic.com")) {
    return rawUrl.replace(/\/\d+x\d+bb\./i, `/${px}x${px}bb.`);
  }
  return rawUrl;
}

export function TrackCover({
  src,
  videoId,
  alt,
  size = "sm",
  className = "",
  iconClassName = "w-5 h-5",
}: TrackCoverProps) {
  const proxyOrigin = useOfflineStore((s) => s.proxyOrigin);
  const isDownloaded = useOfflineStore((s) =>
    videoId ? s.downloadedIds.has(videoId) : false,
  );

  const offlineSrc =
    isDownloaded && videoId && proxyOrigin
      ? `${proxyOrigin}/offline-cover/${encodeURIComponent(videoId)}`
      : "";

  const normalizedSrc = src?.trim()
    ? resizeCoverUrl(
        src.trim().startsWith("//") ? `https:${src.trim()}` : src.trim(),
        size,
      )
    : "";

  const candidates: string[] = [];
  if (offlineSrc) candidates.push(offlineSrc);
  if (normalizedSrc && !candidates.includes(normalizedSrc)) {
    candidates.push(normalizedSrc);
  }
  if (videoId) {
    const hq = `https://i.ytimg.com/vi/${videoId}/hqdefault.jpg`;
    const mq = `https://i.ytimg.com/vi/${videoId}/mqdefault.jpg`;
    if (!candidates.includes(hq)) candidates.push(hq);
    if (!candidates.includes(mq)) candidates.push(mq);
  }

  const [attemptIndex, setAttemptIndex] = useState(0);

  useEffect(() => {
    setAttemptIndex(0);
  }, [offlineSrc, normalizedSrc, videoId]);

  const activeUrl = candidates[attemptIndex];

  if (!activeUrl) {
    return (
      <div
        aria-label={alt}
        className={`flex items-center justify-center bg-gradient-to-br from-zinc-800 via-zinc-900 to-black text-zinc-500 shrink-0 select-none ${className}`}
      >
        <Music className={iconClassName} />
      </div>
    );
  }

  return (
    <img
      src={activeUrl}
      alt={alt}
      referrerPolicy="no-referrer"
      loading="lazy"
      decoding="async"
      onError={() => setAttemptIndex((prev) => prev + 1)}
      className={className}
    />
  );
}
