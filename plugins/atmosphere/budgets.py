"""Per-call VM reservations for the 27 typed Atmosphere methods.

These are hard limits, not measurements. Leave the whole publication hook
at 1.5 million. An omitted method should fail the build instead of silently
reserving a complete grid rebuild for each local point query.
"""
METHOD_FUEL={
    "configure":16_000, "enabled":12_000, "effects":12_000,
    "attach":16_000, "attachment":12_000,
    "setRegion":64_000, "removeRegion":24_000,
    "setFlow":16_000, "setPrecip":16_000,
    "setCloud":48_000, "removeCloud":24_000,
    "setSurface":32_000, "removeSurface":24_000,
    "transition":40_000, "strike":16_000,
    "sample":80_000, "sampleBatch":240_000, "field":32_000,
    "status":12_000, "budget":12_000, "events":16_000, "branch":12_000,
    "inspect":24_000, "profile":16_000, "cloud":20_000, "surface":16_000,
    "contribution":32_000,
}

def apply(methods):
    changed=methods.keys() ^ METHOD_FUEL.keys()
    if changed:
        raise ValueError('Missing or obsolete Atmosphere fuel limits: '+', '.join(sorted(changed)))
    for name,method in methods.items():
        method['fuel']=METHOD_FUEL[name]
