// Hints while aiming the camera (ADR 0053): the measurements of the quality gate, roughly, on a
// small copy of the live picture. They only help; the instance measures the photo itself.
import type { Schemas } from './api'

export type Hinweis = 'naeher' | 'rand' | 'dunkel' | 'blend' | 'ruhig' | 'gut'
// The instance always answers every limit (the schema marks them optional for the input side).
export type Limits = Required<Schemas['Limits']>

/** The hint for one frame (RGBA pixels, as a canvas gives them). */
export function hinweis(d: ImageData, l: Limits): Hinweis {
  const { width: w, height: h, data } = d
  const g = new Uint8Array(w * h)
  const hist = new Array<number>(256).fill(0)
  for (let i = 0; i < g.length; i++) {
    g[i] = (data[4 * i] * 299 + data[4 * i + 1] * 587 + data[4 * i + 2] * 114) / 1000
    hist[g[i]]++
  }
  // Otsu's threshold: the paper is the bright part.
  let [sum, sb, wb, best, t] = [0, 0, 0, -1, 0]
  for (let i = 0; i < 256; i++) sum += i * hist[i]
  for (let i = 0; i < 256; i++) {
    wb += hist[i]
    const wf = g.length - wb
    if (!wb || !wf) continue
    sb += i * hist[i]
    const v = wb * wf * (sb / wb - (sum - sb) / wf) ** 2
    if (v > best) [best, t] = [v, i]
  }
  let [x0, y0, x1, y1, hell, n, glanz] = [w, h, -1, -1, 0, 0, 0]
  for (let y = 0; y < h; y++)
    for (let x = 0; x < w; x++) {
      const v = g[y * w + x]
      if (v <= t) continue
      x0 = Math.min(x0, x)
      x1 = Math.max(x1, x)
      y0 = Math.min(y0, y)
      y1 = Math.max(y1, y)
      hell += v
      n++
      if (v >= 250) glanz++
    }
  if (!n) return 'dunkel'
  const fill = ((x1 - x0 + 1) * (y1 - y0 + 1)) / (w * h)
  const kanten = [x0 <= 1, y0 <= 1, x1 >= w - 2, y1 >= h - 2].filter(Boolean).length
  if (fill < l.min_fill) return 'naeher'
  if (kanten > 0 && kanten < 4) return 'rand'
  // The paper after the contrast step (at most four times brighter), as on the instance.
  const sorted = [...g].sort((a, b) => a - b)
  const [lo, hi] = [sorted[Math.floor(g.length * 0.01)], sorted[Math.floor(g.length * 0.99)]]
  if ((hell / n - lo) * Math.min(4, 255 / Math.max(1, hi - lo)) < l.min_brightness) return 'dunkel'
  if (glanz / n > l.max_glare && hell / n < 245) return 'blend'
  // The steepest steps between neighbours relative to the contrast, as on the instance.
  const steps: number[] = []
  for (let y = y0; y < y1; y++) for (let x = x0; x < x1; x++) steps.push(Math.abs(g[y * w + x] - g[y * w + x + 1]), Math.abs(g[y * w + x] - g[(y + 1) * w + x]))
  steps.sort((a, b) => b - a)
  const k = Math.max(1, Math.floor(steps.length * 0.002))
  const steil = steps.slice(0, k).reduce((a, b) => a + b, 0) / k
  const kontrast = hi - lo
  if (kontrast < 30 || steil / kontrast < l.min_sharpness) return 'ruhig'
  return 'gut'
}
