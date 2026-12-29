from projects import cadquery_project, core_only, expected, one_version, scripted, two_parts, unmade, unmade_text


def run(name, setup, *argv, **more):
    return {"name": name, "setup": setup, "argv": ["run", *argv], **more}


# Times. A STEP header holds the time of writing, so its hashes and the manifest ID differ too. viewer.html embeds
# the preview, whose pixels are equal but whose PNG bytes are not (checked in images, not here).
IGNORE = ["committed_at", "created", "finished_at", "artifact_sha256", "baseline_sha256", "manifest_id", "sha256",
          "v1/viewer.html", "v2/viewer.html", "v3/viewer.html", "out/v1/viewer.html"]
CASES = [
    run("first", scripted, "part.py", "--label", "v1", "--no-view"),
    run("second", one_version, "part.py", "--label", "v2", "--params", "width=44", "--no-view"),
    run("same", one_version, "part.py", "--label", "v2", "--no-view"),
    run("parts", scripted, "parts.py", "--label", "v1", "--no-view"),
    run("parts-again", two_parts, "parts.py", "--label", "v2", "--no-view"),
    run("unmet", expected, "unmet.py", "--label", "v1", "--no-view"),
    run("after-core-only", core_only, "changed.py", "--label", "v3", "--no-view"),
    run("disjoint", core_only, "moved.py", "--label", "v3", "--no-view"),
    run("changed-parts", two_parts, "part.py", "--label", "v2", "--no-view"),
    run("cadquery-project", cadquery_project, "cq.py", "--label", "v1", "--no-view"),
    run("overlap", scripted, "overlap.py", "--label", "v1", "--no-view"),
    run("core-only", one_version, "part.py", "--label", "v2", "--no-preview", "--no-diff", "--no-view"),
    run("no-diff", one_version, "part.py", "--label", "v2", "--no-diff", "--no-view"),
    run("exports", one_version, "part.py", "--label", "v2", "--export", "stl,glb,obj", "--render", "front,top,45:30", "--no-view"),
    run("dry", one_version, "part.py", "--dry-run", "--params", "width=44"),
    run("dry-parts", scripted, "parts.py", "--dry-run"),
    run("dry-failing", scripted, "failing.py", "--dry-run"),
    run("invalid", scripted, "surface.py", "--label", "v1", "--no-view"),
    run("invalid-dry", scripted, "surface.py", "--dry-run"),
    run("surface-kernel", scripted, "surface.py", "--label", "v1", "--validation-profile", "kernel", "--no-view"),
    run("syntax", scripted, "syntax.py", "--label", "v1"),
    run("no-show", scripted, "missing.py", "--label", "v1"),
    run("failing", scripted, "failing.py", "--label", "v1"),
    run("translated", scripted, "vec.py", "--label", "v1"),
    run("noisy", scripted, "noisy.py", "--label", "v1", "--no-view"),
    run("unknown-param", scripted, "part.py", "--label", "v1", "--params", "height=2"),
    run("bad-param", scripted, "part.py", "--label", "v1", "--params", "width"),
    run("bad-render", scripted, "part.py", "--label", "v1", "--render", "sideways"),
    run("bad-export", scripted, "part.py", "--label", "v1", "--export", "stl,dxf"),
    run("no-export", scripted, "part.py", "--label", "v1", "--export", ","),
    run("bad-label", scripted, "part.py", "--label", "a/b"),
    run("legacy", scripted, "part.py", "--output", "v1", "--no-view"),
    run("no-script", scripted, "nope.py", "--label", "v1"),
    run("not-python", scripted, "notes.txt", "--label", "v1"),
    run("cadquery", scripted, "cq.py", "--label", "v1", "--no-view"),
    run("both", scripted, "both.py", "--label", "v1", "--no-view"),
    run("wrong-runtime", scripted, "part.py", "--label", "v1", "--runtime", "cadquery"),
    run("sketch", scripted, "sketch.py", "--label", "v1", "--no-view"),
    run("sketch-dry", scripted, "sketch.py", "--dry-run"),
    run("sketch-later", one_version, "maps.py", "--label", "v2", "--no-view", "--params", "size=8"),
    run("sketch-many", scripted, "many_regions.py", "--label", "v1", "--no-view"),
    run("sketch-many-dry", scripted, "many_regions.py", "--dry-run"),
    run("sketch-and-part", scripted, "map_and_part.py", "--label", "v1", "--no-view"),
    run("sketch-and-part-dry", scripted, "map_and_part.py", "--dry-run"),
    run("sketch-configured", scripted, "maps.py", "--label", "v1", "--no-view", "--build-dir", "out"),
    run("no-arguments", scripted),
    run("only-label", scripted, "--label", "v1"),
    run("no-label", scripted, "part.py"),
    run("two-labels", scripted, "part.py", "--label", "a", "--output", "b"),
    run("dry-key", scripted, "part.py", "--dry-run", "--idempotency-key", "k", "--experimental-changes"),
    run("no-project", unmade, "part.py", "--label", "v1"),
    run("no-project-dry", unmade, "part.py", "--dry-run"),
    run("no-project-configured", unmade, "part.py", "--label", "v1", "--build-dir", "out"),
    run("latin1", unmade_text, "latin1.py", "--label", "v1"),
    # The Python of the cases has CadQuery, and this one has not.
    run("cadquery-missing", scripted, "part.py", "--label", "v1", "--runtime", "cadquery", env={"AGENTCAD_PYTHON": "/usr/bin/false"}, native={"exit": 1, "status": "error", "runtime_source": "command"}),
    run("timeout", scripted, "forever.py", "--label", "v1", env={"AGENTCAD_RUN_TIMEOUT_S": "12"},
        ignore_extra=["active_phase_elapsed_ms", "validation_ms"]),
    run("configured", scripted, "part.py", "--label", "v1", "--no-view", "--build-dir", "out"),
    run("needs-flag", one_version, "part.py", "--label", "v2", "--stage"),
    run("deferred-checks", one_version, "part.py", "--label", "v2", "--defer-checks", "--experimental-changes", "--no-view"),
    run("status-unknown", one_version, "--idempotency-key", "k1", "--status", "--experimental-changes"),
]
for case in CASES:
    case["ignore"] = IGNORE + case.pop("ignore_extra", [])
    case.setdefault("close", 1e-6)
