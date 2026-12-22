# Tutorial 1: Your First PrismScript Image

```prismscript
scene "First Image" {
    resolution 1280 x 720;
    layer main {
        let p = uv * 12.0;
        let wave = sin(p.x) + cos(p.y);
        color = mix(#041122, #00DDEE, wave * 0.25 + 0.5);
    }
    export "first.png";
}
```

Save as `first.pf`, then:

    prismforge check first.pf
    prismforge compile first.pf -o first.pfc
    prismforge render first.pfc
    prismforge run first.pf

Change `12.0` to `3.0` and re-run: the image changes without
recompiling PrismForge. That is the whole point of PrismScript.
More examples live in `examples/` (50 programs).
