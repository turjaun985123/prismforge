# Workflows — which tool for which job

## "Make me a background / wallpaper / stock image"
1. Pick a generator (`references/generators.md`) or write PrismScript
   from a template in `templates/`.
2. Preview small first (1280×720, preview/standard), look at it.
3. Final at target resolution/quality, record seed + command.
4. Deliver the file; never claim marketplace acceptance.

## "Generate a pack / variations"
`batch` (all/category/designs, variations, reject-similar) →
`validate` → `compare` → `contact-sheet --html` → deliver zip +
contact sheet. Resume with `resume` if interrupted.

## "Custom art / exact look"
Write `.pf`: start from nearest template/example, `check`, `run`
small, iterate on formula/palette/params. Use `debug --pixel` for
wrong values, `lint` for cost, `profile` for speed. Compile `.pfc`
for distribution; source and bytecode renders must agree.

## "3D product scene"
Material + camera/environment/geometry/lights (see
`templates/studio-3d.pf`, `templates/refraction.pf`). Small res
first — ray marching is the slow path. DOF only when wanted
(samples cost). Texture blocks for surface detail.

## "Faster"
Measure first (`benchmark`, `profile`). Then: lower quality/res for
previews, `--backend jit` (trusted local, layer scenes), `--gpu`
(6 generator ports) or `--backend gpu|auto` (script WGSL). Quote
only measured numbers with machine/resolution.

## "Embed / automate"
- `.pfc` bytecode runs without source; verifier rejects corrupt files.
- `params` JSON → build UI sliders; `--param` to apply.
- `serve` → gallery + Studio web UI; POST programs to Studio API
  (see repo docs) for PNG or JSON diagnostics.
- `lsp` → editor integration; VS Code grammar in repo `editors/`.
- Website playground → same compiler as WASM in browser.

## "Develop PrismForge itself"
See `references/repo-development.md`. CI-only verification, split
workflows, examples+docs+changelog per feature, visual QA from
artifacts, human eyes final.

## Choosing generator vs script
- Generator: fast, proven look, palette/profile/seed variations.
- Script: exact composition, brand colors, math-driven identity,
  layers/shapes/3D/particles/simulation, parametric product.
- Both: generator for exploration, script to lock the final look.
