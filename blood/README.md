# Native agentcad

This folder holds a rewrite of agentcad in [Blood](https://github.com/anomalyco/blood), a compiled language. It builds a program for Macs with Apple silicon and for x86_64 Linux. The rewrite is experimental and is not part of the Python package. Blood itself is a very early release, so a new version of it can need changes here.

The native program answers every command and every tool of the MCP server itself. It starts Python only to run a CAD script, because such a script is a Python program. Only `run` and the daemon, which keeps build123d loaded between runs, need this. Everything else works on a machine without Python.

Scripts use [build123d](https://github.com/gumyr/build123d) 0.14. [uv](https://docs.astral.sh/uv/) makes the Python that has it:

```sh
uv sync --project blood-python
export AGENTCAD_PYTHON=$PWD/blood-python/.venv/bin/python
```

Run these commands in the folder above. Without the variable, the program uses the `python` in its own folder.

| Folder | Contents |
|---|---|
| `base` | JSON, number formats, hashes, paths, time and file locks, with Python's behavior, and their tests |
| `src/agentcad` | The program with its table of commands |
| `src/cmdline` | The argument parser. It reads `data/texts/cli.json`, which comes from the Python CLI |
| `src/project` | Project discovery, manifests, the printed response and the session log |
| `src/cmd_*` | One folder for each command or group of commands |
| `src/agentcad_mcp`, `src/mcp` | The MCP server |
| `src/probes` | A program that calls library functions directly, for the comparison |
| `native/kernel` | The geometry library: OpenCascade behind one JSON call, written in C++ |
| `native/*.c` | System calls that Blood's library does not have |
| `data` | The texts that the programs contain. `embed.sh` turns them into Blood source files in `texts`. The viewer's `viewer.html`, `page.html` and `favicon.svg` are originals: edit them here, and the Python package reads them too. The scripts in `tools` write most other texts from the Python package, without its passages about CadQuery |
| `src/drawing`, `src/cmd_drawing` | Technical drawings and their command |
| `src/cmd_slicer` | Files for the slicer of a 3D printer |
| `parity` | The comparison with the Python CLI, and the checks of the technical drawings |
| `tools` | Scripts that extract texts and options from the Python package |

## Build and compare

You need Blood 0.0.26, the version that `package.blood` names. Its `blood` command must be on `PATH`. You also need cmake, ninja, uv, and Python 3.12 with Pillow. The other tools depend on the system:

- On a Mac, you need the command line tools of Xcode.
- On Linux, you need clang 16 or later, lld, and the headers and libraries of OpenGL, X11, OpenSSL, zlib, and libcurl 7.85 or later.

```sh
./opencascade.sh
./build.sh
parity/reference.sh ../.venv/reference
PYTHON=../.venv/reference/bin/python parity/all.sh
```

Run `opencascade.sh` once. It downloads OpenCascade 8.0.1 and compiles it in `build/opencascade`, which takes about 10 minutes. After that, `build.sh` builds all programs in less than a minute.

On Linux, the programs run on every x86_64 CPU. If yours has AVX2, you can set `BLOOD_CPU=native` when you build, but the programs then need a similar CPU.

`parity/reference.sh` makes the Python that the comparison needs, in a second or two. Run it again after each change to `src/agentcad`. Keep that Python outside of this folder, because Blood accepts no symbolic links here. It has the same packages as the Python for scripts, and a copy of the Python package that `parity/reference.patch` changed. The patch removes CadQuery from the copy's options, answers and texts, so the native program has to answer exactly as the copy does.

`parity/all.sh` runs every comparison with the Python CLI and prints what differs. On Linux without a display, start it with `xvfb-run -a -s "-screen 0 1280x1024x24 -noreset"`, because the display of plain `xvfb-run` restarts whenever its last program ends. It runs six comparisons at once and takes several minutes. To run only some of them, name them: `parity/all.sh run export`.

`nix build` in the folder above does the same as `build.sh`. It downloads the compiler too, which `package.nix` names.

Nix builds OpenCascade, the geometry library, the programs and the Python for scripts separately, and keeps each result. A change in `src`, `base` or `data` builds the programs again, and a change in `native/kernel` builds only the geometry library again. Both take less than a minute. OpenCascade is compiled again only if `opencascade.sh`, its recipe in `package.nix`, or nixpkgs changes. The package refers to the compiled OpenCascade (about 150 MB), so the garbage collector of Nix does not delete it while the package is in use.

On GitHub, `.github/workflows/native-linux.yml` does both on x86_64 Linux after each change: the four commands above on Ubuntu 24.04, and `nix build`.

## Test

```sh
./embed.sh
blood check
blood lint
blood test
```

The tests are in files whose names end with `_tests.blood`. Some of them draw random input and make sure that a rule holds for all of it:

| Module | Rule |
|---|---|
| `json_text` | Whatever text is written into a JSON string, it is read back as the same text. The writer adds only printable ASCII |
| `versions` | The number of a new version belongs to no version folder and to no record. A folder's name always shows its number again |
| `drawing.figure` | The labels of a drawing keep their order and their distance. They stay where they are if there is room |
| `voxels` | Each region of a grid has the cells that its definition says, and the cells at its surface are those with an open side |

To draw more input, run `blood test --seeds 1000`.

## Technical drawings

`agentcad drawing` makes a technical drawing of each part of a version or of a STEP file. No agent and no script is needed for it:

```sh
agentcad drawing                          # every part of the current version
agentcad drawing v3 --part bracket        # one part of version 3
agentcad drawing housing.step --whole     # a STEP file, drawn as one part
agentcad drawing --exploded               # all parts in one picture, pulled apart
```

The files go to the `drawings` folder of the version. The SVG and the PNG show the front, top and left view with their dimensions, and a picture. The PDF is for a printer. It has A4 pages, and its views are in true size (1:1) if you print it at 100 %. The title block says how wide the frame is, so you can measure whether your printer kept the scale. If a part does not fit on one page in true size, the first page shows all views at a smaller scale, and the next pages show each view in true size, cut into pieces if needed. Neighboring pieces have the same line with two diamonds on it. Cut one piece at this line, and lay it on the other so that the diamonds meet. The lines stay away from the centers of holes where the paper has room for that. A part that needs more than 60 pages gets no PDF.

Holes, round bodies and rounded edges along the X, Y or Z axis have dimensions, and so do tilted holes. Other tilted and curved faces have none, and the title block says so if a part has them. With `--whole`, each part of the model keeps its own holes, so a sleeve in a plate does not change the hole of the plate.

The answer also has the dimensions as numbers in the coordinates of the model, so an agent can read a part without looking at the picture. The same data goes to a JSON file beside the pictures. Holes, round bodies and rounded edges have the same names there as on the sheet: `H1`, `B1`, `E1`. If a round body sits in the hole of another part, the data says which one and with how much play. `agentcad docs drawing` explains all of it. The MCP server has a `drawing` tool, which attaches the pictures too.

The shape does not say what a part is made of or how. State this in `agentcad.toml`, in the folder of your project:

```toml
[production]                     # for every part
material = "PLA"
process = "3D printing"
tolerance_mm = 0.2               # plus or minus 0.2
hole_tolerance_mm = [-0.2, 0]    # diameters of holes: 0 to 0.2 smaller

[production.parts.hub]           # what is different for the part `hub`
material = "PETG"
tolerance_mm = 0.1

[production.parts.shaft]         # another process: nothing from above
material = "steel"
process = "turning"
tolerance_mm = 0.02
```

A part takes the values of `[production]` that it does not state itself. But if it states another process, it takes none of them, because tolerances, settings and notes belong to a process.

The drawing shows these values above its title block, and its data has them too. `agentcad context`, which an agent reads first, has them as `production`. With the tolerances of both parts, the data also has the least and the most play of a fit, and a warning if the parts may not go together. `agentcad docs production` has all keys.

`--exploded` makes one A4 page with a picture of all parts, pulled apart along one axis. Each part has a number, and a list has the names and materials. The picture is not to scale. The program chooses the axis along which the parts come apart best, and `--along x`, `y` or `z` sets another one. A part can pass through another one on its way, so the picture is no proof that the parts can be assembled.

The `Explode` button in the viewer does the same with the 3D model, with a slider for the distance. It also works in a page that you open as a file. Comments stay at their places on the parts. The button is not in Overlay and Spec check, because these need the parts at their real places. The rules for the distances are in `src/drawing/explode.blood` and again in `viewer.html`, so change both together.

In the live viewer, click `Drawing` below the model, or the sheet of paper in the row of a part. The service makes the drawing at that moment, and shows it with links to the four files. A version that was built before this feature has a page without these buttons, so use the command for it.

The views follow ISO 128 in first-angle projection. Only faces and holes along the X, Y or Z axis get a dimension. The answer counts the others in `not_dimensioned`.

`parity/technical_drawings.py` makes parts of known size, and compares the numbers, the lines in the PDF and the answers of the viewer with that size.

## Files for a slicer

In the live viewer, click `Print` below the model. The window lets you choose parts, change their slicer settings, and open them in a slicer on your computer. It can also save them as 3MF, STL, STEP or OBJ. The command does the same:

```sh
agentcad slicer                                      # every part of the current version that is not bought, as a 3MF
agentcad slicer v3 --part hub --open pancakeslicer   # one part, opened in PancakeSlicer
agentcad slicer --part hub --set wall_loops=5        # write a setting for it to agentcad.toml
```

The settings are in `agentcad.toml`, beside the material. An agent can recommend them there, and you change the same ones in the viewer:

```toml
[production.slicer]              # for every part
wall_loops = 3
sparse_infill_density = "20%"

[production.parts.hub.slicer]    # what is different for the part `hub`
wall_loops = 5                   # the screws pull on it
```

Nobody prints a bought part, such as a motor. State that in its table, and it stays out of the files:

```toml
[production.parts.motor]
process = "bought part"          # the word "bought" or "purchased" counts
```

The window lists such parts under `Bought parts`, folded and not chosen. You can still choose one there, or name it with `--part`.

A part can need another form for printing than the one that an assembly shows. For example, it lies on its side, or it has braces that you break off. Build that form as a version of its own, and name its label:

```toml
[production.parts.left_hub]      # the part in the assembly
print_version = "hub"            # the newest successful version with the label `hub`
```

`Print` on the assembly then puts the shape of `hub` in the 3MF, with the material and settings of `[production.parts.hub]`. Build `hub` again after you change the model, because agentcad does not compare the two forms. STL, STEP and OBJ keep the shapes of the assembly.

The names are those of PancakeSlicer and OrcaSlicer. The 3MF has one object for each part, with the settings of that part. The parts lie next to each other on the plate, turned as the model has them. PancakeSlicer reads these settings. Other slicers open the shapes, but they can ignore the settings. The printer, the filament and the temperatures are not in the file, so choose them in the slicer. `agentcad docs slicer` has all keys.

agentcad finds PancakeSlicer, OrcaSlicer, Bambu Studio, PrusaSlicer and UltiMaker Cura. If your PancakeSlicer runs on a server, save the 3MF and drop it on its page.

`parity/slicer.py` makes sure that the meshes are closed and have the right volume, that the settings get into the file, and that a change to `agentcad.toml` keeps its other lines.

## Images

The native program draws on the GPU. Its images differ from Python's in a few edge pixels, because Python draws in software. The `projection_comparison` values of `run` and `diff` are counted from such images, so their last digit can differ too. If there is no GPU, as on most virtual machines, the program also draws in software. Set `AGENTCAD_SOFTWARE_RENDERING=1` to ask for that, for example to get exactly Python's pixels.

On Linux, both programs draw with the OpenGL driver of the X display, so they need one. Without a display, use `xvfb-run -a`. The variable makes only the native program use Mesa's software renderer. To make Python use it too, set `LIBGL_ALWAYS_SOFTWARE=1`.

The comparisons set both. `parity/images.py` makes sure that the software images equal Python's, and that the GPU images are close to them.

## Cached STEP files

Reading a STEP file is often the slowest step of a command. So the program keeps each shape that it read in `~/.cache/agentcad/step`, and later commands load it from there in a few milliseconds. The name of a cache file is the SHA-256 of the STEP file's content, so a changed STEP file is always read again. You can delete the folder at any time.

A shape is kept only if it loads exactly as it was, to the last digit. Shapes with offset surfaces can't be kept, so the program reads their STEP files each time. The cache has at most about 512 MB or 4,096 files, and the oldest files go first. Assemblies that are read with their part names and colors don't use it.

`parity/step_cache.py` makes sure that the answers, pictures and meshes are the same with and without the cache.

## Kept answers about shapes

Two questions can take many minutes for a large model: how much space all parts fill together, and how far the parts are from each other. So `run` and the other commands keep each answer that took more than 0.1 seconds in `~/.cache/agentcad/answers`. If you build a model again without a change, they read the answers from there. If you change one part, they compute the distances of that part and the volume of the whole model again, and read the other distances.

The script itself runs each time. The name of a cache file is the SHA-256 of the question and of the exact shapes, so a part that differs in any digit never gets an old answer. You can delete the folder at any time. It has the same limits as the folder for STEP files.

If you change how the kernel answers one of these questions, change `EDITION` in `src/answer_cache` too. Otherwise, old answers stay in use.

`parity/answer_cache.py` makes sure that the results are the same with and without these answers, and that a part that moved gets new ones.

## Differences from the Python package

The comparisons keep the answers equal to Python's. The native program differs on purpose in these points:

| Topic | The native program |
|---|---|
| CadQuery | It runs only build123d scripts, and refuses a CadQuery script before it creates a version. `agentcad docs runtimes` tells how to port one. A project that was made for CadQuery runs build123d scripts like any other |
| build123d | Scripts run with version 0.14, which contains OpenCascade 8. The Python package asks for version 0.10 and OpenCascade 7.8. `src/agentcad/occt8.py` lets its functions for scripts work with version 8 |
| `geometry_manifest.json` | It notes the version of its own OpenCascade, such as "8.0.1", because the numbers of faces and edges come from there. It accepts a file that Python wrote with the same version, but Python refuses one that this program wrote. A file from another version is refused, because OpenCascade 7.8.1 and 8.0.1 number the faces of a few STEP files differently. Import such a STEP file again |
| `import` | A wrong option or a missing argument ends with status 2, as in all other commands |
| Numbers on the command line | They have to be finite, fit in 64 bits, and be written with ASCII digits |
| Files with text | Guides and requirements have to be UTF-8, whatever the locale is |
| `--help` | The text is always 80 columns wide. Every subcommand shows it, even in a project whose configuration is broken |
| `run` with a retry key | The key stays unused if the folder has no project |
| `promote` | If a project has no accepted version, the answer says "This project has no accepted version." |
| Uploads of `feedback` | Every status from 200 to 299 counts as sent, and redirects are not followed. The error gives the status without the service's own reason |
| `slicer` | Only the native program has this command and the `Print` button in the viewer. The copy of the Python package has it only as options and texts |
| `drawing` | Only the native program has this command, its MCP tool and the buttons in the viewer. The copy of the Python package has them only as options and texts |
| Labels in images | Letters are placed as Pillow does without HarfBuzz |
| Image viewer of the MCP server | It also shows an `inspect` image that belongs to no single entity. Python's viewer fails there |

If a case of a comparison shows such a difference, it has a `native` key with the answer that the native program has to give.

## Follow a change of the Python package

`src/agentcad` in the folder above is the Python package that other people develop. After a merge from there, bring each change of behavior to this folder:

1. Run `parity/reference.sh`. If it can't apply `reference.patch`, correct the patch as its first lines tell.
2. Run the scripts in `tools` again with the Python that `reference.sh` made. They write the texts and options that changed to `data`.
3. Read the Python source of the change and of every function that it calls. Never guess a file name, a key or a constant.
4. For a new command, add a folder `src/cmd_NAME` with `pub fn run(mut ctx: project.Ctx, args: cmdline.Args)`, and add the command to `run_command` in `src/agentcad/main.blood`. Put code that several commands need in a folder of its own.
5. Write cases in `parity/cases/NAME.py` that cover each option, each error and each kind of project. Add projects to `parity/projects.py`.
6. Build, and compare: `../.venv/reference/bin/python parity/compare.py parity/cases/NAME.py --time`.

A case may list keys in `ignore`, and needs a comment that says why the values differ. A case that passes for the wrong reason is worse than one that fails, so make sure that each setup really makes the state that its name says.

## Notes on the language

- `blood guide` prints the documentation, and `blood guide traps` lists common mistakes.
- A file starts with its `namespace` and needs no imports. `blood map --sig 'json.*'` lists what a namespace offers.
- A function lists what it uses of the system after `needs`, and its errors after `fails`.
- `blood build` finds some errors that `blood check` does not find. So build before you commit.
- Blood can't read a file into a program when it builds it. Put such a file in `data/NAMESPACE`, and `embed.sh` makes a constant of it.
- Blood rounds an exact half away from zero in most number formats, and Python rounds it to the even digit. Use `pyfmt` for numbers that a user sees.
- Blood's authors say that its cryptography is not audited. The program uses only its SHA-256. HTTPS goes through the libcurl of the system.
