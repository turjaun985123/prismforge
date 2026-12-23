# Examples index (65 programs in repo examples/)

Read the closest example before writing a new program. Groups:
- Basics/2D: first, sunset, energy, rings, checker, grid, hexglow,
  moire, lissajous, sunburst, arches, tunnel, topo, paper
- Noise/fields: marble, warp, nebula, clouds, aurora, dunes,
  mountains, ocean, coral, lava, flame, frost, ice, cellular,
  reaction (Gray-Scott), magnetic, caustics, bokeh
- Materials/luxury: silk, velvet, pearl, ceramic, chrome, liquid,
  rose-gold, guilloche, prism, holo, circuit, emerald-stage,
  textured-marble (material texture shading)
- Shapes/composition: sunset-shapes, ribbons
- Particles: galaxy-particles, gold-dust
- 3D: studio-gold (product studio), glass-sphere (refraction),
  dof-studio (depth of field)
- Modules: imported + lib/ (import system)
- Animation: animation (deterministic time/frame/fps, helpers,
  export_sequence), halftone-sunrise (per-ink halftone dot
  screens, seamless sunrise/sunset loop; export with
  `prismforge export-video` — blood-port branch, unverified
  until CI, not in a release yet)

All examples above compile + render in CI with distinct-output
(md5) verification. Templates in this skill's templates/ are copies
of first, marble, nebula, studio-gold, glass-sphere.

## Icons and objects (blood-port branch, unverified until CI)

Each is an individual standalone `.pf` file (no library/pack/shared
import), a creative original inspired by its category — not a
same-to-same copy/trace of any existing icon set or artwork.
Params where declared: `style` (variant), `stroke_w`, `ink`, `bg`
(defaults/ranges/style meanings per file header;
`prismforge params <file>`). Render e.g.
`prismforge run examples/icons/compass.pf -o compass.png --overwrite`
or `prismforge run examples/objects/trophy.pf -o trophy.png`.
Custom size: edit `resolution W x H;` in your copy (`run` has no
`--resolution`; icons square) or IDE/playground/MCP export size.
Limits: transparent PNG not supported yet (transparent `bg` still
renders on white; alpha coverage computed/emitted, ready for alpha
export); 3D objects stylized approximations, not photoreal.
Not in a release yet.

- Icons `examples/icons/` (22): compass, location-pin, chevrons,
  target, route, map, book-guide, signpost, info, footsteps, faq,
  hand-pointer, people-guide, status-check, status-x,
  status-warning, status-info, shield, gear-warning,
  plug-disconnect, broken-link, glitch
- Objects `examples/objects/` (14): trophy, dumbbells, paint-can,
  poker-chips, coins, rings, fiber-trails, water-ribbon,
  data-highway, server-corridor, caution-tape, glass-check,
  pawns, earth-horizon
