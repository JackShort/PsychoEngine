# Close views while a detail page is missing

An agent can request extra source faces on an eligible asset. Use this when a projected outline or a leafy canopy breaks up as the camera gets close and a delayed detail page is still outstanding. The renderer uses the extra geometry only on its existing missing-page path. A distant placement, shadow draw or resident detail draw keeps its usual geometry.

## Authoring

For an existing model or prototype, use `models.refinement` in `mode:"on"`. Read the prepared digest from `asset.inspect`. The following `script.run` body retains an existing custom refinement policy. It previews the change before applying it on the same revision.

```venom
@deterministic
pub fn run(_s: str, _i: str) -> Result<str, str> {
    .Ok(r#"{"calls":[{"op":"asset.inspect","args":{"id":"$input.id","revision":"$revision","verify":true}},{"op":"models.refinement","args":{"base":"$revision","id":"$input.id","digest":"$calls.0.asset.digest","mode":"on","settings":{"$spread":"$calls.0.asset.settings.clustered","contourSupport":true,"nearSupportKiB":20},"dryRun":true,"requestKey":"$task/preview"}},{"op":"models.refinement","when":"$calls.1.details.changed","args":{"base":"$revision","id":"$input.id","digest":"$calls.0.asset.digest","mode":"on","settings":{"$spread":"$calls.0.asset.settings.clustered","contourSupport":true,"nearSupportKiB":20},"requestKey":"$task/apply"}}],"return":{"revision":"$revision","details":"$last.details"}}"#)
}
```

`nearSupportKiB` accepts an integer from 0 through 32. It requests up to that many extra KiB of uncompressed vertices and indices per asset at build time. Omitting it or supplying zero leaves the earlier selection intact. Explicit mode replaces the whole policy. Preserve the other settings when editing one option. Use `mode:"auto"` without settings to remove an override, or restore the previous policy from the receipt. A prepared digest mismatch or invalid policy fails before mutation. Save changes and rebuild before inspecting results.

For first import the same option belongs in `settings.clustered.nearSupportKiB`. A masked prototype can use it without becoming a hierarchy. For a procedural conifer the driving cutout surface supplies the policy. Its packaged settings override a preserved local import recipe or Fab import settings. A verified leaf cutout sheet can also be configured after import.

### Trees with opaque branches and leaf cards

Use `canopySupportKiB` on a prepared mixed prototype when the camera can see gaps between branches or through the crown from above. The default is zero. For example, this request keeps other options and allows up to 8 KiB of extra source geometry across all copies of that tree.

```venom
@deterministic
pub fn run(_s: str, _i: str) -> Result<str, str> {
    .Ok(r#"{"calls":[
  {"op":"asset.inspect","args":{"id":"$input.id","revision":"$revision","verify":true}},
  {"op":"models.refinement","args":{"base":"$revision","id":"$input.id","digest":"$calls.0.asset.digest","mode":"on",
    "settings":{"$spread":"$calls.0.asset.settings.clustered","canopySupportKiB":8},"requestKey":"$task/branches"}}
]}"#)
}
```

The option accepts an integer from 0 through 8. At import, set `settings.clustered.canopySupportKiB`. For an existing asset, save and rebuild after changing the option. The receipt confirms the requested policy. Actual selection depends on the geometry, surface permissions and remaining space.

The cooker uses the existing dense canopy survey. It needs one masked layer, a readable 256-pixel leaf mask, at least 512 candidate islands and at least four times as many leaf triangles in the detail mesh as in the ordinary parent. It also needs a declared, fixed opaque part with an unambiguous, distributable material. Wind, cutout and remapped vertices cannot supply solid faces. A procedural sheet has its own setting below.

### Existing cutout sheets

For a verified leaf cutout surface, `mode:"on"` accepts exactly one setting, `nearSupportKiB`. The sheet must carry both the alpha and leaves flags in every prepared level. A procedural mesh that reads its fallback policy from this sheet can consume the request. Other uses of the texture are unaffected. The command never re-encodes the sheet.

```sh
pe --session "$SID" asset.inspect --id "$ID" --revision "$REV" --verify true
pe --session "$SID" models.refinement --base "$REV" --id "$ID" --digest "$DIGEST" --mode on \
  --settings '{"nearSupportKiB":4}' --key canopy
```

`REV` is the `revision` of `session.attach`, and `DIGEST` is `asset.digest` in the first answer.

Use `mode:"off"` to disable the extra faces and `mode:"auto"` to remove the project override. Either operation omits `settings`. The receipt reports the effective value, including a default inherited from the import recipe.

## How the cooker spends the request

Cutout requests for `nearSupportKiB` share 32 KiB. The cooker deducts islands already staged for earlier assets before selecting additional islands. The remaining scene budget and vertex limit still apply at final assembly.

* An opaque hierarchy first runs the ordinary interior pilot. If this pilot finds no missing interior work, it can run the existing optional contour pass, followed by the close-view pass. The latter probes lines through source triangles. It considers both a direct view of a small surface and a shallow view along an outline. The camera must fit between the source surface and the nearest blocker on one side, with a clear background on the opposite side. The probe is local to the model and independent of gameplay cameras.
* Only an owning root can submit those terminal faces. The close pass may add up to one triangle per five regular root triangles, capped at 512 per eligible group. Existing per-root first-split and terminal limits continue to apply. An incomplete survey contributes no new faces. A separate 32 million box and triangle check budget is shared across opted-in groups in a packing pass.
* A cutout prototype retains whole source islands. Where an eligible opacity map is available, the extra pass favors the deepest remaining empty cells across the full crown. Other eligible cards can continue the geometry survey. A pending near addition is bounded by one sixth of the existing waiting triangle count, the available fine range and its requested bytes. Commit happens after the regular allocations and rounding recovery. These near additions together can borrow at most 32 KiB of unused hierarchy space.
* The first eligible dense survey can also use the separate `canopySupportKiB` allowance. Up to half pays for exact opaque branch triangles crossed by the remaining rays. The balance buys complete leaf islands selected from 64 additional overhead directions. Existing near requests have priority. Both additions together fit within one fifth of the waiting triangle count before those additions. All placements share the extra packet, which can use at most 8 KiB of the same unused hierarchy space.
* When both options are active, a branch packet can reuse vertices already in the same coarse mesh. All vertex bytes must match, including UVs, material, normal, wind data and object tag. The cooker can spend the recovered bytes on whole leaf islands, up to 16 more triangles per prototype, chosen from 128 further overhead directions. They share the survey’s existing work limits. The cooker retains every previously chosen face and charges the original packet allowance. If the extra work or index count cannot fit, it keeps the original packet. This optimization can reduce raw geometry bytes while the compressed transfer size increases.
* The ordinary 256 KiB raw hierarchy support limit still applies per pass. Models and prototypes use separate packers. An early opaque request can leave less space for a later group. A request may therefore be partially filled or skipped. A cutout addition that cannot fit at commit is discarded intact. No source texture, UV, placement, material, animation or authoritative state changes.

## What to check

Compare delayed and resident ID masks at equal scale, pose and camera. Count omissions separately from extra pixels and from changes in which actor appears in front. The regular coarse mesh can already extend beyond a detailed silhouette. Additional source faces cannot remove that excess. Test apertures and leaf edges with near, grazing and mounted bearings. Very close cameras, small uncovered islands and camera intersections can still expose holes.

Check the build's preferred startup transfer and gzip fallback separately. Review `geometry.residency`, the `view.records` pages and clusters tables, and the submitted triangle count during delayed playback. The same prototype can be visible at many placements. A per-asset byte cap gives no upper bound on all visible placement costs in a frame.
