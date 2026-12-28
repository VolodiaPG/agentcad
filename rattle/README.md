# Native agentcad

This folder holds a rewrite of agentcad in [Rattle](https://github.com/anthropics/rattle), a Rust-like language. It uses the compiler of [rattle-mpe](https://github.com/punnerud/rattle-mpe), which builds programs for Macs with Apple silicon. The rewrite is experimental and is not part of the Python package.

The native program answers the commands that are ported. It starts the Python package for every other command, so `build/agentcad/agentcad` always accepts the full command line.

| Folder | Contents |
|---|---|
| `src/base` | JSON, number formatting, hashing, paths, time and file locks, with Python's behavior |
| `src/cli` | The argument parser. It reads `src/data/cli.json`, which comes from the Python CLI |
| `src/project` | Project discovery, manifests, the printed response and the session log |
| `src/kernel`, `native/kernel` | The geometry kernel: OpenCascade behind one JSON call, written in C++ |
| `src/app` | The program without its table of commands |
| `proved` | Crates in native Rattle, with contracts and proofs |
| `src/cmd_*` | One crate for each command or group of commands |
| `programs` | The programs that `build.sh` builds |
| `parity` | The comparison with the Python CLI |
| `tools` | Scripts that extract texts and options from the Python package |

## Build and compare

```sh
export RATTLE_SRC=/path/to/rattle-mpe   # at the commit that your compiler was built from
./opencascade.sh
./build.sh --release
parity/all.sh
```

Run `opencascade.sh` once. It downloads OpenCascade 7.8.1 and compiles it in `build/opencascade`, which takes about 10 minutes.

`nix build` in the folder above does the same as the release build. It downloads the compiler too, which `package.nix` names.

Without `--release`, `build.sh` compiles only what changed, which takes seconds. That program is not optimized: it uses about ten times as much CPU time, and some commands are slower than in Python. So measure and compare the release build.

`parity/all.sh` runs every comparison and prints what differs.

## Drawing

The native program draws on the GPU. Its images differ from Python's in a few edge pixels, because Python draws in software. The `projection_comparison` values of `run` and `diff` are counted from such images, so their last digit can differ too. If there is no GPU, as on most virtual machines, the program also draws in software. Set `AGENTCAD_SOFTWARE_RENDERING=1` to ask for that, for example to get exactly Python's pixels.

The comparisons set it. `parity/images.py` makes sure that the software images equal Python's, and that the GPU images are close to them.

## Proved crates

Most of the program is in Rattle's Rust dialect, in `.rs` files, and nothing is proved about it. Three crates are in native Rattle, in `.rt` files. Their functions have contracts, and the compiler accepts a proof that each function keeps its contract for every input. The proofs also show that these functions always end, and that they never panic, overflow or read out of bounds. Only a lack of memory can still stop them.

| Crate | What is proved |
|---|---|
| `json_text` | Whatever text is written into a JSON string, it is read back as the same text. The writer adds only printable ASCII |
| `versions` | The number of a new version belongs to no version folder and to no record. A folder's name always shows its number again, and a label without a `/` can't lead out of the project |
| `voxels` | The approximate volumes come from the right counts: each region has the cells that its definition says, and the cells at its surface are those with an open side |

A crate's contracts are in `src/lib.rt`, and `specs/Lib.antt` defines the words that they use. Read those two to know what is claimed. `proofs/` only has to convince the compiler.

```sh
python proved/prove.py --wrong
```

This proves the crates. Then it makes one mistake at a time in a copy, such as a missing bounds test, and makes sure that the proof is refused. The first run takes about 25 minutes, because it also proves the parts of the standard library that the crates use.

The proofs have limits:

- They are about the source. `build.sh` compiles it with the same compiler, but no proof covers the machine code.
- The callers are not proved, so a public function of a proved crate has no `requires`. It checks its input and returns `None` or an error.
- Nothing is claimed about the C++ part. For example, `voxels` counts the cells correctly, but the geometry library decides which cells a model fills.

## Cached STEP files

Reading a STEP file is often the slowest step of a command. So the program keeps each shape that it read in `~/.cache/agentcad/step`, and later commands load it from there in a few milliseconds. The name of a cache file is the SHA-256 of the STEP file's content, so a changed STEP file is always read again. You can delete the folder at any time.

A shape is kept only if it loads exactly as it was, to the last digit. Shapes with offset surfaces can't be kept, so the program reads their STEP files each time. The cache has at most about 512 MB or 4,096 files, and the oldest files go first. Assemblies that are read with their part names and colors don't use it, and neither do the commands that Python answers.

```sh
python parity/step_cache.py
```

This makes sure that the answers, pictures and meshes are the same with and without the cache.

## Port a command

1. Read the Python source of the command and of every function that it calls. Never guess a file name, a key or a constant.
2. Add a crate `src/cmd_NAME/lib.rs` with `pub fn run(ctx: &mut Ctx, args: &Args) -> Outcome`. Put code that several commands need in a crate of its own.
3. Write cases in `parity/cases/NAME.py` that cover each option, each error and each kind of project. Add projects to `parity/projects.py`.
4. Add the command to the table in `programs/agentcad/main.rs` and its crate to `program.crates`. Build, and compare it: `python parity/compare.py parity/cases/NAME.py --time`.
5. Return `Stop::Defer` for a part that is not ported. Do it before the command prints or writes anything. Mark the case with `"defer": True`.

A case may list keys in `ignore`, and needs a comment that says why the values differ. A case that passes for the wrong reason is worse than one that fails, so make sure that each setup really makes the state that its name says.

## Rules of the language

- `.rs` files are in Rattle's Rust dialect. It has no package manager and no procedural macros, so there is no serde and no regex.
- A crate reads files with `include_str!` only below its own root.
- Index, overflow and slice checks panic in `.rs` files, and a panic ends the process without a message in some cases. `.rt` files have no such checks at run time, so code there needs its proof.
- Match on a `String` with `.as_str()`.
- `extern "C"` takes numbers and raw pointers. Pass text as a pointer and a length, or with a final zero byte.
- `Command` and `Stdio` are in `std::os::darwin::process`, because Rattle's own `std` can't start a process.
- Rattle's guide and reference are in `rattle/docs/` of its repository, and the Rust dialect is described in `rattle/tests/dialect/README.md`.
