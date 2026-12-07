const DEFAULT_ACCENT = "var(--accent)";

export async function extractAccentColor(imageUrl: string): Promise<string> {
  if (!imageUrl) return DEFAULT_ACCENT;

  return new Promise((resolve) => {
    const img = new Image();
    img.crossOrigin = "anonymous";

    const timer = window.setTimeout(() => resolve(DEFAULT_ACCENT), 2500);

    img.onload = () => {
      window.clearTimeout(timer);
      try {
        const canvas = document.createElement("canvas");
        canvas.width = 24;
        canvas.height = 24;
        const ctx = canvas.getContext("2d");
        if (!ctx) {
          resolve(DEFAULT_ACCENT);
          return;
        }
        ctx.drawImage(img, 0, 0, 24, 24);
        const data = ctx.getImageData(0, 0, 24, 24).data;

        let bestR = 250;
        let bestG = 36;
        let bestB = 60;
        let bestScore = -1;

        for (let i = 0; i < data.length; i += 4) {
          const r = data[i];
          const g = data[i + 1];
          const b = data[i + 2];
          const a = data[i + 3];
          if (a < 128) continue;

          const max = Math.max(r, g, b);
          const min = Math.min(r, g, b);
          const lum = (max + min) / 2;
          const sat = max === min ? 0 : (max - min) / (lum > 127 ? 510 - max - min : max + min);

          if (lum < 45 || lum > 225) continue;
          const score = sat * 2.5 + (1 - Math.abs(lum - 140) / 140);
          if (score > bestScore) {
            bestScore = score;
            bestR = r;
            bestG = g;
            bestB = b;
          }
        }

        resolve(`rgb(${bestR}, ${bestG}, ${bestB})`);
      } catch {
        resolve(DEFAULT_ACCENT);
      }
    };

    img.onerror = () => {
      window.clearTimeout(timer);
      resolve(DEFAULT_ACCENT);
    };

    img.src = imageUrl;
  });
}
