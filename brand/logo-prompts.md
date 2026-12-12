# Soma — Brand Mark v2 (3D anime, no core)

Supersedes `soma-logo-concept.html` (v1, with the amber core). Companion comp: [`soma-3d.html`](soma-3d.html) · [`soma-3d.png`](soma-3d.png) · vectors: [`soma-mark-3d.svg`](soma-mark-3d.svg) (shaded) and [`soma-mark.svg`](soma-mark.svg) (flat cut).

## 1. What changed and why

| v1 | v2 | Reason |
| --- | --- | --- |
| Amber orb in the belly | **Removed** | The orb drew "memory" as an organ and read as a power button at small sizes. The pear-shaped container already says "a body that keeps a mind". Removing it makes the face the single focal point. |
| Warm accent = orb | **Warm accent = cheeks** | Two low blush patches keep the warmth, distributed instead of concentrated, and add the anime signature without an extra symbol. |
| Flat vector, no shading | **Soft 3D anime render** | The product is a companion, not a diagram. A rendered character reads friendlier in an app store, on a landing page, and in onboarding. |

Mission mapping is unchanged: the body is the local container, the face is the relationship, the sprout is growth. No antenna (not always listening), no claws (least privilege), no screen (not a device).

## 2. The mark

- Pear-shaped bone-white body, two short arms, two small feet, tiny two-leaf sprout.
- Anime face: two glossy ink dots with one crisp specular highlight each, one curved mouth, two peach blush patches. No nose, no eyebrows, no teeth.
- Soft cel-shaded 3D: key light upper-left, warm bounce from below, thin rim on the upper-right, ambient occlusion at the base, one contact shadow.
- Palette: Bone `#F6EFE5` · Sand `#E3D5C1` · Blush `#EFA993` · Sage `#8AA891` · Ink `#23262E`.
- **Size rule:** the shaded mark needs ≥96 px. Below 32 px use the flat cut (silhouette + eyes + mouth only). Do not scale the 3D render down to a favicon; it turns into a smudge.

## 3. Prompts

### P1 — Primary 3D anime mascot

```
A cute 3D anime mascot for a personal AI assistant, full body, front view, centered on a plain warm off-white
background. A small pear-shaped creature, about the size of a dumpling, with a matte bone-white porcelain body,
softly rounded, no joints, no screen, no antenna, no mechanical parts, no orb or glowing sphere anywhere on it.
Anime-styled face: two glossy ink-black dot eyes, each with one crisp specular highlight, a single small curved
smile, two soft peach blush patches low on the cheeks; no nose, no eyebrows, no teeth. Two short rounded arms
hanging relaxed, two small feet, a tiny two-leaf sage-green sprout on top of its head.
Soft cel-shaded 3D render, anime style: two-tone skin shading, gentle ambient occlusion, a thin bright rim light
along the upper right edge, warm bounce light from below, one soft contact shadow under the feet, clean matte
surfaces, no outline, no texture noise. Palette of warm ivory, sand, peach and sage. Cozy studio lighting,
quiet and approachable, like a character from a modern anime film, not a toy commercial. No text.
```

**Midjourney (anime):** `--niji 6 --style expressive --ar 1:1 --s 180`
**Midjourney (3D film):** `--v 7 --style raw --ar 1:1 --s 250`
**Negative:** `--no text, letters, watermark, glowing orb, ball in belly, power button, belly button, camera lens, outline, black line art, robot, mecha, human face, teeth, extra limbs, busy background`

### P2 — Flat cut for UI and small sizes

```
Minimal flat mascot mark: pear-shaped bone-white creature, two ink dot eyes with a small highlight, one curved
smile, two pale peach blush marks, a tiny two-leaf sprout on top. No shading, no gradient, no outline, flat
colors only, centered, icon-ready, readable at 24 pixels, plain warm bone-white background, no text.
```

### P3 — Anime expression sheet

```
Anime character sheet of the same small bone-white pear-shaped mascot, six expressions in a 3x2 grid on white:
waving hello, listening with a head tilt, thinking with a small dot above its head, sleepy with half-closed eyes,
apologizing with a small bow, and quietly proud with a slightly taller sprout. Identical proportions and palette,
soft cel shading, consistent eye shape and spacing, no text, no background.
```

### P4 — Key visual (landing hero)

```
Soft 3D anime key visual: the small bone-white pear-shaped mascot sitting on a warm wooden desk beside a closed
laptop, looking up at the viewer, a tiny sprout on its head, peach cheeks. Late afternoon window light from the
left, dust motes, shallow depth of field, 50mm lens, cozy and calm, muted warm palette, cinematic anime film
still, no text, no UI, no glowing orb.
```

### P5 — "One mind, many bodies" poster

```
Minimal anime poster: three identical bone-white mascots of different sizes — desktop, phone, tiny edge node —
standing in a quiet room, all facing the same direction, one thin sage thread connecting their heads. Soft cel
shading, warm paper texture, huge negative space, no text, no glow.
```

## 4. Working method

1. **Run P1 on Niji first**, 16–20 outputs. Judge only the silhouette at 25% zoom.
2. Lock the winner, then run P2 as the flat master — the flat cut is the real production asset; the 3D render is the hero image.
3. Trace the flat cut by hand into vector. Do not trace the 3D render; its edges are lighting, not shape.
4. **Gate:** the flat cut must pass at 16 px, in one ink color, on light and dark. If it fails, the face is too detailed, not the size too small.
5. Build the system from the flat cut: app icon, favicon, timeline avatar, expression states; use the 3D render only where the character is large.

## 5. Known risks

- **Bone on sand** disappears. Never place the mark on `#E3D5C1` or similar; use ink, deep warm brown, or `#20242C`.
- **Anime drift.** Niji tends to add lashes, hair strands and outlines. Keep rejecting until the eyes are still plain dots — the restraint is the brand.
- **Sprout at small sizes** becomes a noise pixel. Drop it below 32 px, keep the body silhouette.
