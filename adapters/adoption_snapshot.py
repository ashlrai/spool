#!/usr/bin/env python3
"""Compare existing Spool adoption receipts locally; never fetch or upload data.

Pass two dated downloads.json files, earlier then later. Optionally supply
--repo, --views or --clones files shaped as
{"repository":"ashlrai/spool","observed_at":"2027-01-02T00:00:00Z","data":{...}}.
The data object is the corresponding GitHub repository/traffic aggregate response,
already obtained by the operator. Traffic may also have explicit window_start and
window_end UTC timestamps on the wrapper. No raw visitor rows are returned.
Usage: python3 adapters/adoption_snapshot.py earlier.json later.json [--repo repo.json]
Identity and totals are checked within the files, not authenticated against GitHub.
Output is aggregate observations, not installation or conversion evidence.
"""
import argparse
import json
from pathlib import Path
import re
import sys

from public_numbers import PACKAGES, SPOOL_REPO, star_count, star_time


def require(condition, label):
    if not condition:
        raise ValueError(label)


def number(value, field):
    require(star_count(value), f"invalid {field}")
    return value


def stamp(value, field):
    require(star_time(value), f"invalid {field}")
    return value


def package(name):
    match = re.match(r"^(?:Spool|spool)-(v[0-9]+\.[0-9]+\.[0-9]+)-", name)
    if match:
        tag = match[1]
        for system, (target, app, cli) in PACKAGES.items():
            for cpu in ("aarch64", "x86_64"):
                stem = f"{tag}-{cpu}-{target}"
                if name in {f"Spool-{stem}{end}" for end in app}:
                    return system, "app"
                if name in {f"spool-{stem}{end}" for end in cli}:
                    return system, "cli"
    raise ValueError("unrecognized package in download receipt")


def downloads(row):
    require(isinstance(row, dict) and row.get("repository") == SPOOL_REPO
            and row.get("kind") == "github_release_assets", "wrong download receipt identity")
    observed = stamp(row.get("observed_at"), "download observation time")
    require(isinstance(row.get("assets"), list) and row["assets"], "missing package rows")
    groups = {system: {"app": 0, "cli": 0} for system in PACKAGES}
    assets = {}
    for item in row["assets"]:
        require(isinstance(item, dict) and isinstance(item.get("name"), str), "invalid package row")
        aid = number(item.get("id"), "asset ID")
        release = number(item.get("release_id"), "release ID")
        require(aid and release and aid not in assets, "duplicate or empty asset ID")
        hits = number(item.get("download_count"), "download count")
        system, kind = package(item["name"])
        groups[system][kind] += hits
        assets[aid] = (release, item["name"], hits)
    total = number(row.get("total"), "total")
    require(total == sum(sum(g.values()) for g in groups.values()), "download total does not reconcile")
    claimed = row.get("platforms")
    require(isinstance(claimed, dict) and set(claimed) == set(groups), "invalid platform groups")
    for system, group in groups.items():
        saved = claimed[system]
        require(isinstance(saved, dict) and set(saved) == set(group)
                and all(number(saved[k], "platform count") == count for k, count in group.items()),
                "platform counts do not reconcile")
    return {"observed_at": observed, "total": total, "platforms": groups}, assets


def supplied(row, kind):
    if row is None:
        return None
    require(isinstance(row, dict) and row.get("repository") == SPOOL_REPO
            and isinstance(row.get("data"), dict), f"wrong {kind} receipt identity")
    at = stamp(row.get("observed_at"), f"{kind} observation time")
    data = row["data"]
    if kind == "repository":
        require(data.get("full_name") == SPOOL_REPO, "wrong repository response identity")
        return {"observed_at": at, "stars": number(data.get("stargazers_count"), "stars"),
                "forks": number(data.get("forks_count"), "forks")}
    count = number(data.get("count"), f"{kind} count")
    uniques = number(data.get("uniques"), f"{kind} uniques")
    require(uniques <= count, f"{kind} uniques exceed count")
    start, end = row.get("window_start"), row.get("window_end")
    if start is not None or end is not None:
        require(stamp(start, "traffic window start") < stamp(end, "traffic window end") <= at,
                "traffic window must end at or before observation")
    return {"observed_at": at, "count": count, "uniques": uniques,
            "window_start": start, "window_end": end}


def compare(earlier, later, *, repository=None, views=None, clones=None):
    before, old = downloads(earlier)
    after, new = downloads(later)
    require(before["observed_at"] < after["observed_at"], "download observations are not chronological")
    comparable, resets, changed = [], [], []
    for aid in sorted(old.keys() & new.keys()):
        if old[aid][:2] != new[aid][:2]:
            changed.append(aid)
        elif new[aid][2] < old[aid][2]:
            resets.append(aid)
        else:
            comparable.append({"asset_id": aid, "before": old[aid][2], "after": new[aid][2],
                               "observed_increase": new[aid][2] - old[aid][2]})
    new_ids, missing = sorted(new.keys() - old.keys()), sorted(old.keys() - new.keys())
    return {
        "repository": SPOOL_REPO,
        "discovery": supplied(repository, "repository"),
        "github_traffic": {"views": supplied(views, "views"), "clones": supplied(clones, "clones"),
                           "meaning": "Operator-supplied GitHub traffic aggregates; automation may contribute; not attributable users"},
        "downloads": {"earlier": before, "later": after,
                      "matched_non_decreasing_counter_increase": (sum(r["observed_increase"] for r in comparable)
                                                                  if comparable else None),
                      "comparable_assets": comparable, "reset_asset_ids": resets,
                      "changed_identity_asset_ids": changed, "new_asset_ids": new_ids,
                      "disappeared_asset_ids": missing,
                      "meaning": "File requests, not completed installs or distinct people. Matched increase excludes resets, new, disappeared and changed-identity assets; intervening resets may be unseen."},
        "onboarding": None, "first_user_verified_outcome": None, "paid_conversion": None,
        "conversion_rate": None,
        "limits": "None means unavailable. File identity and totals are checked, not independently authenticated. No cross-source attribution, installation or conversion inference.",
    }


def read(path):
    if path is None:
        return None
    return json.loads(Path(path).read_text(encoding="utf-8"), object_pairs_hook=unique)


def unique(pairs):
    obj = dict(pairs)
    require(len(obj) == len(pairs), "duplicate JSON field")
    return obj


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("earlier")
    parser.add_argument("later")
    for name in ("repo", "views", "clones"):
        parser.add_argument("--" + name, help="optional local aggregate JSON file")
    args = parser.parse_args(argv)
    try:
        result = compare(read(args.earlier), read(args.later), repository=read(args.repo),
                         views=read(args.views), clones=read(args.clones))
    except (OSError, ValueError, RecursionError) as error:
        print(f"Cannot compare receipts: {error}", file=sys.stderr)
        return 2
    print(json.dumps(result, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
