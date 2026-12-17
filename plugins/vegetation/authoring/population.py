"""Stage exact cell patches produced by Vegetation Psychoscript.

A plan binds all prepared references, recipe bytes, persistent candidate keys
and the current project revision. No project edit occurs until commit().
"""
from collections import Counter, defaultdict
from math import cos, sin, radians
from copy import deepcopy
from time import perf_counter
from .workshop import ROOT, LIB, digest, save, visuals
import json

PROGRAM = LIB + "\n" + (ROOT/"authoring/populate.psy").read_text()
BIOMES = json.loads((ROOT/"presets/biomes.json").read_text())
LIMITS = dict(instancesPerRecipe=8192, entities=16384, bodies=4096, expandedBytes=16777216)


def layers(config):
    book = config.get("book", BIOMES)
    all_biomes = [config["biome"]]
    if config.get("blend"):
        all_biomes.append(config["blend"]["neighbour"])
    for community in all_biomes:
        for row in book["biomes"][community] if isinstance(community, str) else community:
            yield {**book["layers"][row["layer"]], **row}


def required(config):
    return sorted({s for row in layers(config) for s in row["species"]} |
                  {row["species"] for row in config.get("landmarks", [])})


def specimen(variants, candidate, age):
    """Select a stable lineage, then its closest cooked age.

    A permutation of the catalogue, a birthday, or the loss of another
    planting must not change the chosen family. A new family wins only
    those candidates for which its independent score is greatest.
    """
    if not variants:
        raise ValueError("vegetation.empty_variants " + candidate)
    if len(variants) == 1:
        return variants[0]
    families = defaultdict(list)
    for model in variants:
        families[model.get("specimen") or model["key"]].append(model)
    lineage = max(families, key=lambda name: (digest([candidate, name]), name))
    return min(families[lineage], key=lambda m: (abs(m["age"]-age), m["age"], m["key"]))


def grouped(plan, assets):
    groups, lookup, persistent = {}, defaultdict(list), {}
    cols = plan["columns"]
    for row in plan["rows"]:
        x = dict(zip(cols, row))
        if x["rejection"]:
            continue
        if x["id"] in persistent:
            raise ValueError("vegetation.duplicate " + x["id"])
        layer = plan["layers"][x["layerIndex"]]
        variants = assets[x["species"]]
        model = specimen(variants, x["id"], x["age"])
        index = (plan["id"], x["cell"], layer["layer"], model["key"], bool(layer["collider"]))
        key = "grove-"+digest(index)[:19]
        lookup[key].append((x, model))
        persistent[x["id"]] = dict(cell=x["cell"], placement=x)
    for key, entries in sorted(lookup.items()):
        entries.sort(key=lambda e: e[0]["id"])
        first, plant = entries[0]
        layer = plan["layers"][first["layerIndex"]]
        visual = dict(kind="group", parts=list(visuals(plant).values()))
        recipe = dict(visual=visual, transforms=[])
        offset = 0
        if layer["collider"] and plant["colliders"]:
            proxy = plant["colliders"][0]
            radius = proxy["radius"]
            offset = max(radius, proxy["top"][1] * .5)
            recipe["body"] = dict(kind="static", terrain=False, shape=dict(
                type="capsule", halfHeight=max(0, offset-radius), radius=radius))
            visual["translation"] = [0, -offset, 0]
        for slot, (x, _) in enumerate(entries):
            a, b = radians(x["yawDeg"])*.5, radians(x["leanDeg"])*.5
            rotation = [cos(a)*sin(b), sin(a)*cos(b), -sin(a)*sin(b), cos(a)*cos(b)]
            scale = x["scale"]
            # Rebase the whole rigid transform so an offset collider cannot
            # displace the root when the tree leans.
            length = offset * scale
            world = [x["x"]+sin(2*a)*sin(2*b)*length, x["y"]+cos(2*b)*length,
                     x["z"]+cos(2*a)*sin(2*b)*length]
            recipe["transforms"].append(dict(translation=world, rotation=rotation, scale=[scale]*3))
            persistent[x["id"]].update(group=key, entity=f"{key}--{slot}", model=plant["name"])
        n = len(entries)
        expanded = n * (len(json.dumps(visual)) + len(json.dumps(recipe.get("body"))) + 176)
        if n > LIMITS["instancesPerRecipe"] or expanded > LIMITS["expandedBytes"]:
            raise ValueError(f"vegetation.budget.instance {key} {n} placements {expanded} bytes")
        groups[key] = dict(cell=first["cell"], layer=layer["layer"], model=plant["name"],
                           recipe=recipe, members=[x["id"] for x, _ in entries], expandedBytes=expanded)
    return groups, persistent


def explain(plan, key):
    if isinstance(key, str):
        row = next((x for x in plan["rows"] if x[0] == key), None)
    else:
        row = min(plan["rows"], key=lambda x: (x[3]-key[0])**2+(x[5]-key[1])**2, default=None)
    if row is None:
        return None
    data = dict(zip(plan["columns"], row))
    data.update(layer=plan["layers"][row[1]], engine=plan["index"].get(row[0]),
                source=plan["base"], units=dict(position="m", slope="degrees"))
    return data


def stats(plan, cooked):
    fine = coarse = draws = colliders = 0
    uses = Counter()
    for group in plan["groups"].values():
        n = len(group["members"])
        uses[group["model"]] += n
        if "body" in group["recipe"]:
            colliders += n
        record = cooked[group["model"]]
        for ref in record["refs"].values():
            fine += n * ref["report"]["fine"]["triangles"]
            coarse += n * ref["report"]["coarse"]["triangles"]
            draws += max(1,len(ref.get("rig",{}).get("zones",[])))
    return dict(estimate=True, trianglesAllFine=fine, trianglesAllCoarse=coarse,
                drawsPerGroupEstimate=draws, colliders=colliders, modelReuse=dict(uses),
                meshBytes=sum(cooked[m]["stats"]["meshBytes"] for m in uses),
                animationBytes=sum(cooked[m]["stats"]["animationBytes"] * len(cooked[m]["parts"]) for m in uses),
                expandedTemplateBytes=sum(g["expandedBytes"] for g in plan["groups"].values()),
                counts=plan["counts"], reasons=plan["reasons"])


def signature(plan):
    return digest([plan[k] for k in ("base","id","configuration","catalog","ops","index",
                   "conflicts","unmatched","rows","groups","layers","cache","binM","assetsVerified")])


class Population:
    def __init__(self, workshop, plant_models):
        self.ws = workshop
        self.p = workshop.client
        self.assets = {name: rows if isinstance(rows, list) else [rows]
                       for name, rows in plant_models.items()}
        self.cooked = {v["name"]: v for group in self.assets.values() for v in group}
        self.receipts = {}
        self.commits = {}

    def catalog(self):
        return {name: {role: ref["digest"] for role, ref in record["refs"].items()}
                for name, record in self.cooked.items()}

    def _sites(self, code, inputs, tag):
        """Retry only a bounded read-only geometry query after a VM step limit."""
        try:
            result = self.ws.run(code, inputs, tag, lib=PROGRAM)
            method = "interactive"
        except RuntimeError as exc:
            packet = exc.args[0] if exc.args else None
            if not isinstance(packet, tuple) or len(packet) < 2 or packet[0] != "script.run":
                raise
            try:
                fault = json.loads(packet[1])
            except (TypeError, ValueError):
                raise exc from None
            if not isinstance(fault, dict) or fault.get("kind") != "StepExceeded":
                raise
            # A job captures the current revision. Never mix a newer terrain or
            # asset state into an interactive preview that started earlier.
            expected = (inputs["cfg"] if tag == "sites" else inputs)["base"]
            latest = self.p.call("session.attach")["revision"]
            if latest != expected:
                raise ValueError(f"vegetation.stale_preview expected {expected}, head {latest}") from exc
            result = self.ws.run(code, inputs, tag, lib=PROGRAM, background=True)
            latest = self.p.call("session.attach")["revision"]
            if latest != expected or result["base"] != expected:
                raise ValueError(f"vegetation.stale_preview expected {expected}, head {latest}")
            method = "background"
        result["work"]["execution"] = method
        return result

    def propose(self, config, previous=None):
        base = self.ws.base
        assets = {}
        for name, rows in self.assets.items():
            if not rows:
                raise ValueError("vegetation.empty_variants " + name)
            # A broad variant must be accounted for regardless of list order.
            assets[name] = dict(width=max(m["recipe"]["canopy"]["radiusM"] for m in rows),
                                trunk=max(m["recipe"]["trunk"]["radiusM"] for m in rows))
        missing = sorted(set(required(config)) - assets.keys())
        if missing:
            raise ValueError("vegetation.missing_asset " + ", ".join(missing))
        inputs = dict(config, base=base, book=config.get("book", BIOMES), assets=assets)
        # Do not trust cached sites across independent authoring sessions,
        # terrain edits, asset replacement or unrelated configuration edits.
        # Only a successful commit in this Population can establish this link.
        if previous and previous.get("cache") and self.commits.get(base) == previous.get("plan"):
            editable = {"roads","streams","exclusions","masks","soil","sunlight","region","rules","overrides"}
            old = previous["configuration"]
            changed = {k for k in set(config) | set(old) if k not in old or k not in config or
                       digest(config[k]) != digest(old[k])}
            if (changed <= editable and previous.get("binM") and previous["catalog"] == self.catalog()
                    and previous["plan"] == signature(previous)):
                prior = {k:previous[k] for k in ("layers", "rows", "cache", "unmatched", "binM")}
                mode = ("reroute" if changed <= {"roads"} else
                        "populate" if "overrides" in changed else "refresh")
                return self._sites(f"return await vegetation.{mode}(ctx.input.cfg,ctx.input.prior)",
                                   dict(cfg=inputs,prior=prior), "sites")
        return self._sites("return await vegetation.populate(ctx.input)", inputs, "population")

    def preview(self, config, previous=None, before=None):
        start = perf_counter()
        prior = previous or {}
        if prior and prior["id"] != config["id"]:
            raise ValueError("vegetation.population_mismatch")
        if prior and prior.get("plan") != signature(prior):
            raise ValueError("vegetation.previous_signature")
        plan = self.propose(config,previous)
        groups, records = grouped(plan, self.assets)
        old = prior.get("groups", {})
        previous_index = prior.get("index", {})
        born, gone = records.keys() - previous_index.keys(), previous_index.keys() - records.keys()
        changed = {k for k in records.keys() & previous_index.keys()
                   if records[k]["placement"] != previous_index[k]["placement"]}
        updates = [k for k in groups if k not in old or groups[k] != old[k]]
        removed = sorted(old.keys() - groups.keys())
        ops = deepcopy(list(before or []))
        ops.extend(dict(op="geometry.remove", id=k) for k in removed)
        ops.extend(dict(op="geometry.instance", id=k, recipe=groups[k]["recipe"]) for k in updates)
        affected = sorted({groups[k]["cell"] for k in updates} | {old[k]["cell"] for k in removed})
        plan.update(groups=groups, index=records, catalog=self.catalog(), ops=ops,
                    configuration=deepcopy(config), affectedCells=affected, updatedGroups=updates, removedGroups=removed,
                    new=sorted(born), removed=sorted(gone), moved=sorted(changed), unchanged=len(records)-len(born)-len(changed))
        plan["assetsVerified"] = self.ws.lineage(self.cooked.values(), plan["base"])
        estimates = stats(plan, self.cooked)
        used = {ref["id"] for v in self.cooked.values() for ref in v["refs"].values()}
        materials = [r["bytes"] for k,r in plan["assetsVerified"].items() if k not in used]
        estimates.update(surfaceBytes=sum(materials), surfaces=len(materials),
                         preparedBytes=sum(r["bytes"] for r in plan["assetsVerified"].values()))
        for label, field in (("entities",None),("bodies","Body")):
            req = {} if not field else dict(component=field)
            existing = self.p.call("scene.query", revision=plan["base"], fields=["id"], limit=1, **req)["total"]
            old_count = len(previous_index) if not field else prior.get("stats",{}).get("colliders",0)
            count = plan["accepted"] if not field else estimates["colliders"]
            proposed = existing - old_count + count
            estimates[label] = dict(existing=existing, proposed=proposed, limit=LIMITS[label])
            if proposed > LIMITS[label]:
                raise ValueError(f"vegetation.budget.{label} {proposed} > {LIMITS[label]}")
        plan.update(stats=estimates, plan=signature(plan), generationMs=(perf_counter()-start)*1000)
        if ops and not (plan["conflicts"] or plan["unmatched"]):
            self.p.call("scene.patch", base=plan["base"], ops=ops, dryRun=True)
        assert self.p.call("session.attach")["revision"] == plan["base"]
        return plan

    def commit(self, plan, request_key):
        if not request_key or plan["plan"] != signature(plan) or plan["catalog"] != self.catalog():
            raise ValueError("vegetation.stale_recipe_or_asset")
        if plan["conflicts"] or plan["unmatched"]:
            raise ValueError(f'vegetation.override_conflict {plan["conflicts"]} {plan["unmatched"]}')
        if request_key in self.receipts:
            saved = self.receipts[request_key]
            if saved["plan"] != plan["plan"]:
                raise ValueError("vegetation.request_key_mismatch")
            return saved
        current = self.p.call("session.attach")["revision"]
        if current != plan["base"]:
            raise ValueError(f'vegetation.stale_preview expected {plan["base"]}, head {current}')
        actual = self.ws.lineage(self.cooked.values(), current)
        if actual != plan["assetsVerified"]:
            changed = sorted(k for k in set(actual)|set(plan["assetsVerified"])
                             if actual.get(k)!=plan["assetsVerified"].get(k))
            raise ValueError("vegetation.changed_inputs " + ", ".join(changed))
        if not plan["ops"]:
            return dict(revision=current, plan=plan["plan"], changed=0)
        result = self.p.call("scene.patch", base=current, ops=plan["ops"], requestKey=request_key)
        self.ws.base = result["revision"]
        receipt = dict(plan=plan["plan"], revision=self.ws.base, changed=result["changes"])
        self.receipts[request_key] = receipt
        self.commits[self.ws.base] = plan["plan"]
        return receipt

    def checkpoint(self, plan, request_key):
        """Return a portable checkpoint of the current committed population.

        Retain the returned digest separately and the Workshop's models and
        materials folders beside the checkpoint. No engine files are copied.
        """
        receipt = self.receipts.get(request_key)
        head = self.p.call("session.attach")["revision"]
        if (not receipt or receipt["plan"] != plan["plan"] or
                self.commits.get(head) != plan["plan"] or receipt["revision"] != head or
                signature(plan) != plan["plan"] or plan["catalog"] != self.catalog()):
            raise ValueError("vegetation.uncommitted_checkpoint")
        if plan["assetsVerified"] != self.ws.lineage(self.cooked.values(), head):
            raise ValueError("vegetation.changed_inputs")
        payload = dict(version=1, plan=plan, receipt=receipt, request=request_key,
                       program=digest(PROGRAM), book=digest(self.ws.book),
                       surfaces=self.ws.surfaces, models={k:digest(m) for k,m in self.cooked.items()},
                       families={k:[m["name"] for m in rows] for k,rows in self.assets.items()})
        return payload, digest(payload)

    @classmethod
    def reopen(cls, workshop, payload, *, expected):
        """Attach a checked population in a new session on the same revision."""
        if payload.get("version") != 1 or digest(payload) != expected:
            raise ValueError("vegetation.checkpoint_digest")
        if payload["program"] != digest(PROGRAM) or payload["book"] != digest(workshop.book):
            raise ValueError("vegetation.changed_library")
        plan = payload["plan"]
        receipt = payload["receipt"]
        if receipt["plan"] != plan["plan"] or signature(plan) != plan["plan"]:
            raise ValueError("vegetation.checkpoint_plan")
        current = workshop.client.call("session.attach")["revision"]
        if current != workshop.base or current != receipt["revision"]:
            raise ValueError("vegetation.checkpoint_revision expected " + receipt["revision"] +
                             ", head " + current)
        if workshop.surfaces or workshop.cache:
            raise ValueError("vegetation.checkpoint_requires_empty_workshop")
        records = {}
        for name, checksum in payload["models"].items():
            if (len(name) != 19 or not name.startswith("veg-") or
                    any(k not in "0123456789abcdef" for k in name[4:])):
                raise ValueError("vegetation.checkpoint_model " + name)
            file = workshop.folder / "models" / (name + ".json")
            try:
                record = json.loads(file.read_text())
            except (OSError, ValueError) as e:
                raise ValueError("vegetation.checkpoint_missing_model " + name) from e
            if (checksum != digest(record) or record["name"] != name or
                    "veg-" + record["key"][:15] != name):
                raise ValueError("vegetation.checkpoint_model " + name)
            records[name] = record
        obj = cls(workshop, {k:[records[n] for n in names] for k,names in payload["families"].items()})
        if obj.catalog() != plan["catalog"] or records != obj.cooked:
            raise ValueError("vegetation.checkpoint_catalog")
        if plan["assetsVerified"] != workshop.lineage(records.values(), current):
            raise ValueError("vegetation.changed_inputs")
        if current != workshop.client.call("session.attach")["revision"]:
            raise ValueError("vegetation.checkpoint_revision changed during verification")
        workshop.surfaces.update(payload["surfaces"])
        workshop.cache.update({m["key"]:m for m in records.values()})
        obj.receipts[payload["request"]] = receipt
        obj.commits[current] = plan["plan"]
        return obj, plan
