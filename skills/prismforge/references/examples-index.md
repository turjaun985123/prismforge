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

All examples compile + render in CI with distinct-output
(md5) verification. Templates in this skill's templates/ are copies
of first, marble, nebula, studio-gold, glass-sphere.
