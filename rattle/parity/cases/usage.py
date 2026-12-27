"""Usage errors: cli.py `_usage_error_payload`, `run`'s recovery and Click's parser."""
from projects import (broken, broken_cadquery, built, cadquery, configured, edit_only, empty, fresh, many_scripts, one_script, scripts)

CASES = []


def case(name, argv, setup=fresh, **more):
    CASES.append({"name": name, "setup": setup, "argv": argv, **more})


LINES = {
    # Unknown options and Click's suggestions.
    "unknown-option": ["context", "--nope"], "close-option": ["docs", "--runtim", "x"], "two-close": ["view", "a", "--section-fli"],
    "many-close": ["view", "a", "--hid"], "group-close": ["view", "a", "--isolat-grou"], "no-view-close": ["run", "a.py", "--no-viem"],
    "help-close": ["init", "--hel"], "attached": ["measure", "a", "--featurez=1"], "short": ["context", "-x"], "short-word": ["context", "-help"],
    "root-option": ["--nope"], "root-option-close": ["--hepl", "context"], "root-short": ["-V"], "group-option": ["skill", "--nope"],
    "sub-option": ["instructions", "show", "--targe", "x"], "nested-option": ["cloud", "billing", "top-up", "--amount", "5"],
    "flag-value": ["measure", "a", "--features=yes"], "help-value": ["context", "--help=1"], "dash-value": ["init", "--force="],
    "quote-option": ["init", "--it's"], "space-option": ["init", "--a b"],
    # Missing values and parameters.
    "needs-argument": ["init", "--name"], "needs-build-dir": ["context", "--build-dir"], "needs-label": ["run", "a.py", "--label"],
    "missing-file": ["measure"], "missing-second": ["diff", "1"], "missing-option": ["export", "a.step"], "missing-argument-first": ["export"],
    "missing-choice": ["cloud", "retention", "preview"], "missing-cloud": ["cloud", "run"], "missing-required-option": ["cloud", "run", "p", "s"],
    "missing-email": ["subscribe"], "missing-view": ["render", "a.step"], "missing-recover": ["recover"], "missing-part": ["parts", "show", "1"],
    "missing-comment": ["review", "comment"], "missing-status-key": ["changes", "restore", "--experimental-changes"],
    # Values that don't convert.
    "bad-choice": ["docs", "--runtime", "occt"], "bad-choice-equals": ["init", "--runtime=python"], "bad-choice-quote": ["skill", "show", "--runtime", "it's"],
    "bad-target": ["instructions", "install", "--target", "both"], "bad-viewer": ["viewer", "restart"], "bad-axis": ["measure", "a", "--axis", "x"],
    "bad-int": ["measure", "a", "--limit", "ten"], "bad-int-float": ["measure", "a", "--limit", "1.5"], "low-int": ["measure", "a", "--limit", "0"],
    "low-negative": ["feedback", "x", "--max-entries", "-3"], "high-int": ["render", "a", "--view", "iso", "--msaa", "17"],
    "bad-float": ["measure", "a", "--diameter", "wide"], "plain-int": ["cloud", "measure", "p", "two"], "cloud-low": ["cloud", "measure", "p", "0"],
    "range-both": ["cloud", "activity", "--limit", "101"], "range-zero-min": ["cloud", "job", "p", "j", "--wait-seconds", "61"],
    "bad-timeout": ["inspect", "a", "--validation-timeout", "-1"], "bad-timeout-text": ["inspect", "a", "--validation-timeout", "soon"],
    "bad-size": ["render", "a", "--view", "iso", "--size", "big"], "wide-size": ["render", "a", "--view", "iso", "--size", "9000x10"],
    "zero-size": ["render", "a", "--view", "iso", "--size", "0x10"], "huge-size": ["render", "a", "--view", "iso", "--size", "8000x8000"],
    "invocation-order": ["measure", "a", "--limit", "0", "--axis", "q"], "order-reversed": ["measure", "a", "--axis", "q", "--limit", "0"],
    "option-before-missing": ["export", "--build-dir", "x"], "bad-and-missing": ["cloud", "measure", "--nope"],
    "file-absent": ["feedback", "--file", "absent.md"], "file-second": ["feedback", "--send-diagnostics", "no.json", "--file", "no.md"],
    # Extra words.
    "extra": ["context", "now"], "extras": ["init", "a", "b c"], "extra-after-dashes": ["measure", "a", "--", "--b"],
    "extra-group": ["parts", "list", "1", "2"], "extra-docs": ["docs", "a", "b"],
    # Commands that don't exist.
    "unknown": ["nope"], "unknown-close": ["contxt"], "unknown-several": ["vie"], "helper": ["fillet_edges", "x"], "helper-load": ["load_step"],
    "unknown-sub": ["skill", "instal"], "unknown-sub-nested": ["cloud", "billing", "topup"], "unknown-after-dashes": ["--", "nope"],
    "unknown-quote": ["it's"], "unknown-empty": [""], "unknown-underscore": ["_x"],
    # Groups without a subcommand.
    "bare": [], "bare-skill": ["skill"], "bare-instructions": ["instructions"], "bare-cloud": ["cloud"], "bare-billing": ["cloud", "billing"],
    "bare-review": ["review"], "missing-command": ["skill", "--build-dir", "x"], "root-dashes": ["--"],
}
for name, argv in LINES.items():
    # The `changes` group refuses a line before Python reads its subcommand's options.
    case(name, argv, **({"defer": True} if name == "missing-status-key" else {}))
for label, setup in (("empty", empty), ("cadquery", cadquery), ("configured", configured)):
    case(f"{label}-unknown", ["nope"], setup)
    case(f"{label}-run", ["run", "--wat"], setup)
    case(f"{label}-runtime", ["run", "a.py", "--label", "l", "--runtime", "python"], setup)
    case(f"{label}-skill-sub", ["skill", "show", "--nope"], setup)
case("unknown-edit", ["nope"], scripts)
case("unknown-edit-empty", ["boss"], edit_only)
case("unknown-option-edit", ["--nope"], scripts)

RUNS = {
    "script-option": ["run", "--script", "a.py", "--label", "x"], "script-equals": ["run", "--script=a b.py"], "file-option": ["run", "--file", "a.py"],
    "output-alias": ["run", "a.py", "--output", "o", "--bogus"], "label-and-output": ["run", "--output=o", "a.py", "--label=l", "--wat"],
    "dash-label": ["run", "a.py", "--label=-x", "--wat"], "dry-run": ["run", "a.py", "--dry-run", "--wat"], "flag-attached": ["run", "a.py", "--dry-run=true"],
    "kept": ["run", "a.py", "--render", "iso", "--params", "w=1", "--no-view", "--wat", "--export=stl", "--label", "l"],
    "dash-value": ["run", "a.py", "--render=-45:30", "--wat"], "ambiguous": ["run", "--wat", "value", "a.py"],
    "ambiguous-only": ["run", "--wat", "value"], "extra-script": ["run", "a.py", "b.py"], "extra-script-label": ["run", "a.py", "b.py", "--label", "l"],
    "runtime-kept": ["run", "a.py", "--runtime", "x", "--build-dir", "gen"], "bad-profile": ["run", "a.py", "--validation-profile", "all"],
    "no-label-value": ["run", "a.py", "--label"],
}
for name, argv in RUNS.items():
    case(f"run-{name}", argv)
case("run-one-script", ["run", "--wat"], one_script)
case("run-many-scripts", ["run", "--wat"], many_scripts)
case("run-scripts", ["run", "--wat", "edit.py"], scripts)
case("run-runtime-cadquery", ["run", "--runtime", "no"], cadquery)
case("run-runtime-broken", ["run", "--runtime", "no"], broken_cadquery)
case("run-ambiguous-exists", ["run", "--wat", "part.py"], one_script)
case("broken-review", ["review", "show"], broken_cadquery, defer=True)
case("broken-parts", ["parts", "list"], broken)
case("changes-sub", ["changes", "show"], defer=True)
# Python reports a usage error of `import` as an internal error, so the line stays with Python.
case("import-usage", ["import"], defer=True)
case("valid-dashed-value", ["run", "a.py", "--label", "--render"], defer=True)

# The top-level help, with the guide of the project's runtime.
for label, setup in (("empty", empty), ("fresh", fresh), ("cadquery", cadquery), ("configured", configured), ("broken", broken_cadquery)):
    case(f"help-{label}", ["--help"], setup)
case("help-before-command", ["--help", "context"])
