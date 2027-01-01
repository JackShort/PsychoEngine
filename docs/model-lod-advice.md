# Measured startup mesh advice

Use `models.prepare` to evaluate the startup geometry of an existing rigid model. CLI, MCP and Venom scripts use the same command. New projects can [import their intended detail mesh](models.md#import-local-and-licensed-assets) first, before making a measured derivative.

To give a model several levels with a stated number of triangles or error, skinned or not, use [`model.levels`](modeler.md#levels-of-detail) instead.

## Preview

Supply a pinned revision, a source asset ID, an unused candidate ID, a startup triangle cap, a raw stream byte cap and accepted quality limits. These are project decisions. The planner supplies no silent budget increases.

```sh
pe --session "$SID" models.prepare --base "$REV" --source rack --id rack-startup --dry-run true \
  --settings '{"coarseTriangles":1400,"lodAdvice":{"maxStreamBytes":95000,"maxAddedStretch":0.005,"maxSilhouetteError":0.06}}'
```

`REV` is the `revision` of `session.attach`. The advice is in `details.lodAdvice`.

| Field in limits | Meaning |
|---|---|
| `maxStreamBytes` | Raw startup geometry including its stream header, between 1 byte and 1 GiB |
| `maxAddedStretch` | Maximum increase in severe UV area, a fraction from 0 to 1 |
| `maxSilhouetteError` | Maximum mismatch against fine masks, a fraction from 0 to 1 |
| `minMaterialContinuity` | Optional minimum of one minus matching-pixel linear RGB error |
| `maxDepthRmsMetres` | Optional nonnegative maximum RMS depth error across matching pixels |

A face has severe distortion if the UV Jacobian has a singular-value ratio above 10 or the UV area collapses over a positive physical area. For each textured piece, subtract the fine severe fraction, clamp negative differences to zero and weight by that piece’s fine surface area. The response also includes raw severe fractions. Silhouette, depth and material measurements share four 96 × 96 CPU views of the fitted model and 256-pixel maps.

`alreadyFits` leaves the original in place. `noFit` means no tested allocation met all constraints. Neither result proposes a new asset. Check `currentViolations`, `candidates[].violations` and `reason` when present. `recommended` includes the smallest measured startup stream among passing candidates, with a delivered face-count tiebreaker. Use `recommendation.index` to see the measured trial.

## Adopt separately

Pass the exact returned settings and the same source and pinned revision. Include a fresh request key for adoption and reuse it on retry. `SETTINGS` is `details.lodAdvice.recommendation.settings` from the preview.

```sh
pe --session "$SID" models.prepare --base "$REV" --source rack --id rack-startup \
  --settings "$SETTINGS" --key adopt-rack
```

Compare `details.digest` in the answer with `recommendation.digest`. They have to be the same.

The host checks the source digest, source record including grant metadata, delivered face and stream limits and expected payload digest before writing the derivative. Manual allocations use `coarseTriangles` and `coarseAllocation:{sourceDigest,targets,maxStreamBytes}`. Provide one positive target per source piece in `models.inspect` pieces order. The sum and actual delivered triangles must fit the cap. The optional `sourceRecord` and `expectedDigest` pins are present on measured recommendations. The projected display threshold is inherited or explicitly supplied through `settings.threshold`. Keep other operations, including rigging and atlas baking, separate.

The derivative retains the decoded detail stream, materials, texture maps, fitted bounds, active cluster policy and source grant chain. Review `models.compatibility` before [replacing a model](models.md#replace-content-without-losing-the-run). Keep required source archives. Verify the compressed build, actual geometry path and relevant camera poses separately.

## Review and adopt a private batch

Open a project with `session.open` and omit `branch` to get a private branch. Use the returned revision as `base`. Preview every asset first, each with its own budget. That leaves the branch unchanged. Then adopt the approved ones, check each with `models.compatibility` and replace the original with `models.replace`. Compare `fab.credits` before and after.

`noFit`, `alreadyFits`, `unsupported` and `incompatible` keep the original.

Edits are individually committed. On an unexpected error, keep the branch isolated and inspect its head before retrying. Start the next edit from the revision that the one before returned.

A test with a synthetic project, since removed, covered preview, pinned adoption, private grants, fallback, idempotent retries and main-branch isolation.

The program [model-lod.venom](../examples/programs/model-lod.venom) does this for up to 15 models: `{"assets":[{"id":"rack","coarseTriangles":1400,"maxStreamBytes":95000}]}` previews them, and `"apply":true` adopts what was recommended.

## Method and limits

The planner measures a conservative simplification after joining fully identical rigid vertices within each material. A one-face probe observes what can survive each chart boundary. Its actual delivered count seeds the allocation. It is not assumed to be a mathematical minimum. The planner inverts the importer’s rounded proportional allocation to derive an additional total target from the probes. It measures distinct plans using the existing counts, observed counts, fitted areas, source face counts and supplied cap. At most twelve plans are tested. Replaying the winning plan must reproduce its complete model digest. No monotonicity of quality, returned triangle counts or byte costs is assumed.

Advice covers the conventional path. A model that asks for clusters uses a separate cluster tree instead. The probes omit other scene objects, user-controlled cameras and runtime lighting. Skins, morphs and clips require separate review. CPU estimates and raw geometry caps cannot guarantee display quality, compressed startup cost or frame rate.

## Measured results

In six private adoption checks, every accepted payload matched its preview after stable-ID replacement. The After Hours window fell from 1,016 to 1,015 startup triangles and from 88,808 to 78,116 raw stream bytes. Four-view silhouette mismatch fell from 47.31% to 0.97%. A ship with a 30,000-face cap produced a verified 14,239-face option. Its original 7,000-face cap returned `noFit` for the requested quality. These are CPU and asset checks. The [earlier browser observations](models.md#recover-a-distorted-startup-mesh) cover a different set of manually selected budgets.

