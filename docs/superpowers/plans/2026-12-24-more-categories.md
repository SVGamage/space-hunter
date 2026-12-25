# More Categories Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** "Clean up" also finds graphics shader caches, downloaded AI models, the build output and package caches of more developer tools, and the web caches of four common apps. Each one is recognised by more than its name, and the user reads what is lost before ticking it.

**Architecture:** The Categories stay data in `cleanup/categories.toml`. The schema gets four small additions: `requires_child`, `without_child`, a `requires_sibling` that may be a pattern, and `{env:NAME}` for stores that were moved. `find` stops matching files against rules that only want folders, which pays for the added patterns. The app's list gets headings that show a sum and can be closed.

**Tech Stack:** Rust as before. No new crate.

**Spec:** [docs/superpowers/specs/2026-12-18-space-hunter-design.md](../specs/2026-12-18-space-hunter-design.md), section "Getting space back". Terms: [GLOSSARY.md](../../../GLOSSARY.md). Disposal: [ADR 0005](../../adr/0005-safe-categories-delete-permanently.md).

> **Where it appears:** in the present list of Categories, wherever the [UI revamp](2026-12-24-ui-revamp.md) puts that. Without the revamp it is the "Clean up" tab in `ui/volume.rs`, as now. Only Task 7 touches the app. The proposed release is 0.5.0; the UI plan carries the ruling on the order.

## Rulings (confirmed by the owner on 2026-12-25)

The owner accepted R100 to R109 with one change to R101: Maven's `target` is Review, not Safe. They are recorded in the spec.

- **R100 What an entry needs before it ships.** A page of the vendor that names the folder, or two independent sources *and* a look at a real installation. Every entry names its sources in the table (`source`). Recommended, because the GPU vendors publish no page about their folders, and a wrong path deletes the wrong thing. An entry that misses this is left out of the release, not shipped with a guess.
- **R101 Safe is only what a tool fetches or builds again without anything of the user in it.** Shader caches, package caches and intermediate files are Safe. AI models, Python environments, final build output (Maven's `target` included), the local Maven repository and Unity's `Library` are Review: they are large to fetch again, may be the only copy of something, or hold small settings. Recommended: Safe is deleted for good, so a doubt decides for Review.
- **R102 A store that shares files between its items is offered as a whole.** Ollama always; Hugging Face when it has its shared `blobs` folder, and otherwise model by model. Recommended: taking single files out of such a store breaks other models. Reading Ollama's manifests to offer single models is left out; `ollama rm` does that.
- **R103 Moved stores are found through a fixed list of environment variables** (table below), read once from the app's own process. A value is used only together with a fixed subfolder or a required marker, never as "empty this folder". Recommended: AI models and package caches are exactly what people move to a second drive. The price is that a variable set only inside one tool or terminal isn't seen.
- **R104 Of an app's folder only the named web cache folders are cleaned:** `Cache`, `Code Cache`, `GPUCache`, never the folder around them, although Microsoft's own steps for Teams empty all of it. Recommended: the same folder holds cookies and settings ([Electron](https://www.electronjs.org/docs/latest/api/app), [WebView2](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/user-data-folder)). It frees less, and nobody is signed out.
- **R105 Program Files stays closed.** Steam's shader cache is in `steamapps\shadercache` of each library, by default inside Program Files. No hole is made in that Protected Path, so Steam is left out of this version. Recommended: "never touches Program Files" is worth more than one cache.
- **R106 Built-in Categories still come before Custom Rules.** A user's own rule for Unity's `Library`, such as the example in our config template, then finds nothing any more, and an age limit in it no longer applies. Recommended with a line in the changelog: the other order would let a catch-all Custom Rule swallow all Categories. Nothing is ticked by itself, so nothing is cleaned unnoticed.
- **R107 "Select all Safe" includes the new Safe Categories.** Recommended: that is what Safe means. The cost is time: games compile shaders again, and builds download packages again. The descriptions say so.
- **R108 The list shows headings with sum and count that can be closed; within a heading the largest comes first.** All are open at first. Since 0.4.0 the headings are the Risk Levels, with sum and count (R80); headings by group go inside a Risk Level when it has more than about twelve rows. Recommended over a separate page per heading: one list, one plan. The table order still decides which Category gets a folder.
- **R109 Links are not followed.** A store moved with a junction is found neither at the old place nor at the new one. Recommended: a Scan never follows links, and cleaning through one could surprise. A Custom Rule covers such a case.

## The new Categories

**Marker** (new term) is what proves that a folder is what its name says. `P` = path alone (a fixed place), `S` = needs this beside it, `C` = needs this inside it, `¬C` = must not have this inside it. "Closed" = the exe names for `warn_if_running`. Paths leave out `{users}\AppData\` (`Local\…`, `LocalLow\…`, `Roaming\…`) and `{volume}\**\` (`**\…`); `~` is `{users}`.

### Graphics (all Safe, contents of the folder)

They are compiled again, and the first start of each game or app is slower. Files in use are skipped as now. There is no exe to name, because every program that draws uses them.

| Id | Paths | Source | State |
|---|---|---|---|
| `graphics.directx` | `Local\D3DSCache` | [DirectX spec](https://github.com/microsoft/DirectX-Specs/blob/master/d3d/ShaderCache.md): caches are in temporary storage and Disk Cleanup clears them. It names no folder; [Microsoft's forum](https://techcommunity.microsoft.com/t5/discussions/d3dscache-directory/td-p/2595977) does. | look at a real one |
| `graphics.nvidia` | `Local\NVIDIA\{DXCache,GLCache}`, `LocalLow\NVIDIA\PerDriverVersion\DXCache` | [r/TechSupport guide](https://rtech.support/guides/clearing-shader-cache/) (`GLCache`, `PerDriverVersion`), [The Windows Club](https://thewindowsclub.com/clear-nvidia-amd-or-autocad-graphics-cache). No page of NVIDIA was found. | look at a real one |
| `graphics.amd` | `Local\AMD\{DxCache,GLCache,VkCache}` | [Kudu](https://usekudu.com/cleaners/amd), The Windows Club. No page of AMD was found; its app has "Reset Shader Cache". | look at a real one; drop what isn't there |
| `graphics.intel` | `LocalLow\Intel\ShaderCache` | r/TechSupport guide, [answer in Microsoft's forum](https://learn.microsoft.com/en-us/answers/a/7789987). Some name `Local\Intel\ShaderCache`: not used. | look at a real one |

### AI models (Review, so recycled; `ai.hf_transfer` is Safe)

A full Recycle Bin is likely here. The plan already warns about that and offers permanent deletion with a confirmation.

| Id | Paths and variables | Marker | What is lost, how it comes back |
|---|---|---|---|
| `ai.hf_shared` | contents of `~\.cache\huggingface\hub`, `{env:HF_HOME}\hub`, `{env:HF_HUB_CACHE}` | C `blobs`, `CACHEDIR.TAG` | All models and datasets downloaded from Hugging Face. Downloaded on next use, if they are still offered and the user still has access. |
| `ai.hf_models` | whole `…\hub\{models,datasets,spaces,kernels}--*`, same three places | the two dashes in the name, P | One target per model, as above. |
| `ai.hf_transfer` | contents of `~\.cache\huggingface\xet`, `{env:HF_HOME}\xet` | P | Data that speeds up uploads. An interrupted upload starts from the beginning. The docs say to remove the folder when space is needed. |
| `ai.ollama` | contents of `~\.ollama\models`, `{env:OLLAMA_MODELS}` | C `blobs`, `manifests` | All models. Pulled again by name; **those made with `ollama create` can't be downloaded.** Closed: `ollama.exe`, `ollama app.exe`. |
| `ai.lm_studio` | whole `~\.lmstudio\models\*\*` | P, publisher and model level | One target per model. **Imported models may be the only copy.** Closed: `lm studio.exe`. |
| `ai.torch_hub` | contents of `~\.cache\torch\hub\checkpoints`, `{env:TORCH_HOME}\hub\checkpoints` | P | Weights downloaded by Python programs, fetched on next use. |

Sources: [Hugging Face cache](https://huggingface.co/docs/huggingface_hub/guides/manage-cache) and [its variables](https://huggingface.co/docs/huggingface_hub/package_reference/environment_variables), [Ollama on Windows](https://docs.ollama.com/windows) and [FAQ](https://docs.ollama.com/faq), [LM Studio](https://lmstudio.ai/docs/app/advanced/import-model), [PyTorch Hub](https://docs.pytorch.org/docs/2.16/hub.html). The Hugging Face token is at `HF_HOME\token` and Ollama's configuration is in `.ollama`: both are outside every path here.

**The Hugging Face store in detail.** Without Windows' Developer Mode there are no symbolic links and the files are inside each model's folder, so deleting one model frees its space. With links, newer versions keep one copy per file in `hub\blobs\…`, shared by several models. A model's folder is then nearly empty, and deleting `blobs` alone breaks all of them. So: if `hub` has `blobs`, `ai.hf_shared` claims all of `hub` as one target and nothing below it is looked at. Otherwise `ai.hf_models` lists the models. This needs only `requires_child` and the order in the file.

### Developer

| Id | Paths and variables | Marker | Risk | What is lost, how it comes back |
|---|---|---|---|---|
| `dev.dotnet_obj` | `**\obj` | S `*.{cs,fs,vb}proj`, C `project.assets.json` | Safe | Intermediate files; the next build makes them ([MSBuild](https://learn.microsoft.com/en-us/visualstudio/msbuild/common-msbuild-project-properties), [dotnet clean](https://learn.microsoft.com/en-us/dotnet/core/tools/dotnet-clean)). |
| `dev.dotnet_bin` | `**\bin` | S `*.{cs,fs,vb}proj` | Review | Built programs, and what they wrote beside themselves while being tried out, such as a database. |
| `dev.maven_target` | `**\target` | S `pom.xml` | Review | Build output, possibly the only copy of a built program; `mvn clean` removes it too. Source still to be added. |
| `dev.maven_repo` | contents of `~\.m2\repository` | P | Review | Downloads come back; own builds that were installed there but never released do not ([Maven](https://maven.apache.org/guides/introduction/introduction-to-repositories.html)). |
| `dev.gradle_build` | `**\build` | S `build.gradle{,.kts}` | Review | Build output, possibly the only copy of a released app package ([Gradle](https://docs.gradle.org/current/userguide/base_plugin.html)). |
| `dev.flutter_build` | `**\build` | S `pubspec.yaml` | Review | As above (`flutter clean`). Source still to be added. |
| `dev.cmake_build` | `**\{build,cmake-build-*}`, `**\out\build\*` | C `CMakeCache.txt`, ¬C `CMakeLists.txt` | Review | Build output, and the options set for it, which are only in `CMakeCache.txt` ([CMake](https://cmake.org/cmake/help/latest/manual/cmake.1.html)). ¬C keeps away from builds made inside the source folder. |
| `dev.python_venv` | `**\{.venv,venv}` | C `pyvenv.cfg` | Review | Installed packages. Python calls it [disposable](https://docs.python.org/3/library/venv.html), but someone has to know what was in it, and an app installed this way stops working. |
| `dev.go_build` | `Local\go-build\??`, `{env:GOCACHE}\??` | S `trim.txt` | Safe | Build cache ([go](https://pkg.go.dev/cmd/go)). The `??` folders only, so found fuzzing inputs in `fuzz` stay. |
| `dev.go_modules` | contents of `~\go\pkg\mod`, `{env:GOPATH}\pkg\mod`, `{env:GOMODCACHE}` | C `cache\download` | Safe | Downloaded modules ([reference](https://go.dev/ref/mod#module-cache)). They are read-only files, which `delete.rs` already handles. |
| `dev.cargo_registry` | contents of `~\.cargo\{registry,git}\{cache,src,db,checkouts}`, same in `{env:CARGO_HOME}` | P | Safe | Downloaded crates ([Cargo](https://doc.rust-lang.org/cargo/guide/cargo-home.html)). Not `bin`, not `credentials.toml`. |
| `dev.pub_cache` | `Local\Pub\Cache\{hosted,git}`, `{env:PUB_CACHE}\{hosted,git}` | P | Review | Downloaded packages; `dart pub get` fetches them. Tools activated with `dart pub global` may have to be activated again ([variables](https://dart.dev/tools/pub/environment-variables), [cache](https://dart.dev/tools/pub/cmd/pub-cache)). |
| `dev.unity_library` | `**\Library` | S `ProjectSettings`, C `ArtifactDB` | Review | Unity imports everything again, which can take hours; the project must be closed ([Unity](https://docs.unity.com/en-us/engine/current/manual/get-started/project-configuration/default-directories)). Closed: `unity.exe`. |
| `dev.unreal_derived` | `**\{Intermediate,DerivedDataCache}` | S `*.uproject` | Safe | Built and derived again ([folders](https://dev.epicgames.com/documentation/en-us/unreal-engine/unreal-engine-directory-structure), ["disposable"](https://dev.epicgames.com/documentation/en-us/unreal-engine/using-derived-data-cache-in-unreal-engine)). Not `Saved`: it has autosaves. Closed: `unrealeditor.exe`. |
| `dev.terraform` | `**\.terraform\providers` | the two names together | Safe | Provider plugins; `terraform init`. Not all of `.terraform`: it also holds the [active workspace](https://developer.hashicorp.com/terraform/cli/init), and losing that could aim the next command at the wrong one. |
| `dev.test_browsers` | `Local\ms-playwright\{chromium,firefox,webkit,ffmpeg}*-*`, same in `{env:PLAYWRIGHT_BROWSERS_PATH}`; `~\.cache\puppeteer\*`; `Local\Cypress\Cache\*` | P; names as listed | Safe | Test browsers; one install command each ([Playwright](https://playwright.dev/docs/browsers), [Puppeteer](https://pptr.dev/api/puppeteer.configuration), [Cypress](https://docs.cypress.io/app/references/advanced-installation)). Never all of `ms-playwright`: only the named browsers. Profiles with logins of Playwright's MCP server are [in a folder of their own](https://github.com/microsoft/playwright-mcp). |
| `dev.electron_cache` | contents of `Local\electron\Cache` | P | Safe | Downloaded Electron builds ([Electron](https://www.electronjs.org/docs/latest/tutorial/installation)). |

### Apps (all Safe, contents of `{Cache,Code Cache,GPUCache}`)

| Id | Folder | Closed | Source |
|---|---|---|---|
| `app.teams` | `Local\Packages\MSTeams_8wekyb3d8bbwe\LocalCache\Microsoft\MSTeams\EBWebView\*`, and `Roaming\Microsoft\Teams` of the old Teams | `ms-teams.exe`, `teams.exe` | [Microsoft](https://learn.microsoft.com/en-us/troubleshoot/microsoftteams/teams-administration/clear-teams-cache) for the root; the level below is to be looked at |
| `app.discord` | `Roaming\discord` | `discord.exe` | [How-To Geek](https://www.howtogeek.com/686597/how-to-clear-discord-cache-files-on-desktop-and-mobile/) and others; Electron docs |
| `app.slack` | `Roaming\Slack` | `slack.exe` | [Kudu](https://usekudu.com/cleaners/slack), Electron docs |
| `app.vscode` | `Roaming\Code`, plus `CachedExtensionVSIXs` | `code.exe` | [VS Code's source](https://github.com/microsoft/vscode/blob/main/src/vs/platform/environment/common/environmentService.ts) for the last one, Electron docs for the others |

### Looked at and left out

| Candidate | Why |
|---|---|
| Steam `shadercache` | R105, and only forum posts describe it. One of them says Steam goes on believing the shaders are there. |
| uv cache | Its docs say it is [never safe to change the cache directly](https://docs.astral.sh/uv/concepts/cache/). |
| Unreal's Zen store | A running server owns it and may also keep cooked output there. |
| Spotify | Downloads for offline use can't be told from the cache by their folder. It has "Clear cache" itself. |
| Epic and Steam launchers' web cache | Epic says to [delete the folder](https://www.epicgames.com/help/c-34254770/c-0/a20673770), but it is a browser profile with a sign-in, and what is inside wasn't confirmed. |
| Python `__pycache__` | Thousands of tiny targets for little space, many of them inside installed programs. |
| Hugging Face `datasets` and `assets` | Processed data, partly made from the user's own files. |
| Web UIs for images, their model folders | Collected by hand; no store that knows where a file came from. |
| Terraform `modules`, Flutter `.dart_tool` | Small. |
| Android emulators, JetBrains folders | Emulators are user data; JetBrains is thought to keep Local History beside its caches. Neither was researched. |
| Docker, WSL | Already a Tunable. |

## Global Constraints

- Core stays at Rust 1.85 and builds on macOS and Linux. No new crate. No network access (ADR 0003): sources are text in the table.
- No entry's path, description or test may lead to a login, cookie, setting, saved game or the user's own document.
- Nothing is ticked by itself, no Category deletes outside a Cleanup Plan, and every rule key that decides is checked again right before deleting.
- The 24 present Categories find exactly what they find today, in the same order.
- `find` never reads a file: it knows names, sizes and dates from the Tree only.
- All other texts in `strings.rs`; no colours or font sizes outside `ui/theme.rs`.

## Review Focus

1. **A folder that only looks like build output.** → Task 3 `each_marker_is_needed`, `source_folder_called_build_is_left_alone`, `library_folder_of_music_is_left_alone`.
2. **A store left half deleted.** → Task 4 `shared_store_is_one_target`, `models_are_listed_without_a_shared_store`, `ollama_is_all_or_nothing`.
3. **A variable that points at the user's own folder or a drive.** → Task 2 `a_variable_is_never_emptied_without_a_marker`, `a_drive_or_relative_value_gives_nothing`.
4. **Logins and settings.** → Task 5 `profile_files_are_never_targets`.
5. **The marker is gone or changed between finding and deleting.** → Task 1 `run_checks_children_again`, `run_checks_a_sibling_pattern_again`.
6. **A marker that another Category deletes first,** so that the second one is skipped. That is why `bin` isn't recognised by `obj` beside it. → Task 3 `no_marker_is_another_categorys_target`.
7. **Slow finding.** → Task 1 `folder_rules_never_look_at_files`, and the benchmark.

---

## What was checked before planning (2026-12-24)

**Speed**, with a throwaway program outside the repository that calls the real `find`: 2,000,001 made-up entries, 250,000 of them folders, three profiles, optimised, best of 3. Other work ran on the same PC, so the figures are rough; two rounds with the present code differed by up to a factor of 2.2, and the lower one is shown.

| Categories and rules | Present code | Files skipped for folder rules |
|---|---|---|
| The 24 of today | 0.58 s | 0.15 s |
| and 4 more `**` patterns | 2.3 s | 0.27 s |
| and 8 more `**`, 40 fixed places | 3.8 s | 0.38 s |
| and 12 more `**`, 60 fixed places | 4.5 s | 0.46 s |

So a fixed place costs nothing measurable, and each `**` pattern costs about 0.3 to 0.4 s on 2 million entries. This plan adds 11 of them. The change in the last column was tried in a copy: a rule with `kind = "dir"` or `scope = "contents"` can never match a file, so a file isn't stepped through it. With it the new table is faster than today's. The page stays responsive either way, because finding is a background job.

**Read in the code:**

| Question | Answer |
|---|---|
| Can the schema express the candidates? | Fixed places, `{a,b}`, `*`, `??` and `**`: yes. Missing: something *inside* the folder, a sibling whose name varies (`*.csproj`), and moved stores. |
| Is a sibling checked before deleting? | Yes, `sibling_exists` in `delete.rs`, with the exact name. A pattern there would find nothing, so it has to change too. Recycling goes through the same `open_root`. |
| Who wins an overlap? | From the top down, the first folder a rule accepts; there, the first rule in file order whose filters pass. Nothing below is looked at. In the plan no target is inside another. |
| Links | A junction is in the Tree without contents, so it gives no target. |
| Blind spot of `list_rows` in `ui/cleanup.rs` | It starts a heading whenever the group *changes*, so entries of a group must stay together in the file. |

**Not checked:** none of the new folders was looked at on a real installation; that is Task 6. Names marked there as assumed: `trim.txt` (Go), `ArtifactDB` (Unity), the level below `EBWebView` (Teams), all GPU folders, and the exe names. AMD's and NVIDIA's own pages were not found. Known only from search summaries, not from reading the page: Microsoft's forum on D3DSCache, The Windows Club, Kudu, How-To Geek, Epic's help page and Unity's manual. Whoever writes the entry opens its source first. How far the shared store of Hugging Face is in use on Windows is unknown.

---

### Task 1: Markers, and a faster `find`

**Files:**
- Modify: `crates/space-hunter-core/src/cleanup/{category,pattern,find,plan,delete}.rs`, `src/config.rs`, `benches/view.rs`

**Interfaces:**
- Produces:
  ```rust
  pub struct Rule {            // and the same two in `Filter`
      // …
      /// A name or name pattern that must exist next to the match.
      pub requires_sibling: Option<String>,
      /// Each must exist inside the match: a name, or a short path such as `cache\download`.
      #[serde(default)] pub requires_child: Vec<String>,
      /// None of these may exist inside the match.
      #[serde(default)] pub without_child: Vec<String>,
  }
  /// One name with `*`, `?` and `{a,b}`. New, in pattern.rs; `Seg` does the matching.
  pub(crate) struct NamePattern(/* … */);
  impl NamePattern {
      pub fn parse(s: &str) -> Result<Self, PatternError>;   // refuses `**`, `\`, `/`
      pub fn literal(&self) -> bool;
      pub fn matches(&self, name: &[u16]) -> bool;
  }
  ```
- **Notes:**
  - All three keys are checked when the table or `space-hunter.toml` is read, so a mistake is a problem with a line and not a rule that silently finds nothing.
  - `requires_child` and `without_child` with `kind = "file"` are an error. With either, the match must be a folder.
  - In `find`, looking for children happens only at a folder whose path already matches, so it isn't cached.
  - In `open_root`, a sibling without wildcards stays one `GetFileAttributesW`. One with wildcards lists the parent through `Lister`. If the parent can't be listed, the marker counts as missing. `without_child` is the other way round: any error except "not found" counts as *there*, so in doubt nothing is deleted.
  - A child marker is never followed through a link: `requires_child` accepts only a real file or folder.
  - A Custom Rule with a sibling name that contains `{` or `}` changes its meaning. Names like that are rare; the changelog says it.
  - `Rule` and `Filter` are built by hand in tests in `find.rs` and `plan.rs`; those need the new fields.
  - Skipping files: one `bool` per pattern beside `patterns` in `walk`.

- [x] **Step 1: Write the failing tests.** `pattern.rs`: `name_pattern_matches_one_name`, `name_pattern_refuses_paths`. `find.rs`: `child_marker_is_needed`, `every_child_marker_is_needed`, `child_marker_can_be_a_short_path`, `forbidden_child_stops_a_claim`, `sibling_can_be_a_pattern`, `next_rule_gets_what_the_first_refused`, `folder_rules_never_look_at_files` (same Findings, and a file called `node_modules` isn't one). `delete.rs`: `run_checks_children_again`, `run_checks_a_sibling_pattern_again`, `in_doubt_a_forbidden_child_counts`. `shell.rs`: `recycling_checks_children_too`. `config.rs`: `rules_can_use_child_markers`, `bad_marker_is_a_problem_with_a_line`.
- [x] **Step 2: Run to verify they fail.**
- [x] **Step 3: Implement.** Add "find with 24 and with 60 Categories, 2 million entries" to `benches/view.rs`.
- [x] **Step 4: Run tests**; all present tests in `find.rs` and `category.rs` pass unchanged apart from the new fields.
- [x] **Step 5: Commit.** `git commit -m "feat(core): rules can ask for what is inside a folder"`

**Target:** `find` with the full table under 1 s for 2 million entries.

---

**As built (Task 1), 2026-12-25:** as planned, with one more key that came up in Task 4: `nothing_but`, a list of names. A folder with anything else in it is left alone. A rule that looks inside a folder goes as one or not at all: if a part of the folder is protected or too new, nothing of it is taken.

### Task 2: Stores that were moved

**Files:**
- Modify: `crates/space-hunter-core/src/cleanup/{env,category}.rs`, `crates/space-hunter-app/src/session/testing.rs` (its `environment()`)

**Interfaces:**
- Produces:
  ```rust
  /// The variables a template may name (R103).
  pub const STORE_VARIABLES: [&str; 10] = [
      "HF_HOME", "HF_HUB_CACHE", "OLLAMA_MODELS", "TORCH_HOME", "GOCACHE", "GOMODCACHE",
      "GOPATH", "CARGO_HOME", "PUB_CACHE", "PLAYWRIGHT_BROWSERS_PATH",
  ];
  pub struct Environment {
      // …
      /// Of STORE_VARIABLES, those with a usable value on this Volume.
      pub stores: Vec<(String, Vec<u16>)>,
  }
  ```
- **Notes:**
  - `{env:NAME}` in `expand`: a name not in the list is `ExpandError::Unknown`, one without a value gives no paths. The default place and the variable are two entries in `paths`; when both are the same folder, `walk` already claims it once.
  - `detect` reads the values and passes them through `win::resolve`, which drops what isn't on this Volume. Dropped as well: relative paths, UNC paths, a bare drive, values with `;` or a wildcard, and values with `~` or `%…%` that nobody expanded.
  - The variables are those of the app's process. When it runs as administrator under another account, they are that account's. That can only hide a moved store, not make a wrong one a target, because of the markers.
  - `ProtectedPaths::builtin` goes through every `contents` template, so a moved store's own folder is kept like the others.
  - A Scan of `D:` finds what was moved there; the Scan of `C:` finds what was left behind at the default place.

- [x] **Step 1: Write the failing tests.** `store_variable_expands`, `unset_variable_gives_nothing`, `unknown_variable_is_an_error`, `a_drive_or_relative_value_gives_nothing`, `a_store_on_another_volume_is_left_out`, `same_folder_twice_is_claimed_once`; in `category.rs` `a_variable_is_never_emptied_without_a_marker`: a template that is only `{env:…}` must be in a rule with `requires_child`.
- [x] **Step 2: Run to verify they fail.**
- [x] **Step 3: Implement.** Tests set `stores` by hand; none changes a real variable.
- [x] **Step 4: Run tests**, on every OS for `expand`.
- [x] **Step 5: Commit.** `git commit -m "feat(core): find stores that were moved with a variable"`

---

### Task 3: Sources, and the Developer Categories

**Files:**
- Modify: `crates/space-hunter-core/src/cleanup/{categories.toml,category.rs,find.rs}`

**Interfaces:**
- `Category` gets `pub source: Vec<String>`, at least one `https://` address. It is for whoever maintains the table; the app doesn't show it. The 24 present entries get theirs too, by the same standard (R100). If one can't be sourced, that is reported and the entry stays as it is.
- **Notes:**
  - Order inside "Developer" where paths overlap: `dev.cargo_target` before `dev.maven_target`; `dev.flutter_build`, `dev.gradle_build`, `dev.cmake_build` for `build`.
  - A Review folder can hold a Safe one (`build` with a `node_modules` in it). The outer one is claimed and recycled: the careful one wins. The other way round, the inner one goes with the Safe folder. That is right only because Safe folders hold nothing of the user's, and it is a reason to be strict with R101.
  - The description of every entry says what is lost and how it comes back, in one or two sentences, like the present ones. Those in the tables above are the content, not the wording.
  - `builtin_risks_and_disposals` says today that every `dev.` entry is Safe. It becomes a table of all ids with their Risk Level, so a change of risk is always a change of that test.

- [x] **Step 1: Write the failing tests.** The table: `every_category_has_source_risk_and_text`, `risk_of_every_category_is_as_ruled`, `groups_stay_together_in_the_file`, `no_path_names_a_login_or_a_setting` (a list of names such as `Cookies`, `Login Data`, `credentials.toml`, `token`, `.ollama` alone, `Saved`, `User`), `no_marker_is_another_categorys_target`. In `find.rs`, for each Category one made-up tree through a table-driven `each_category_finds_its_tree`: path in, targets and size out. `each_marker_is_needed` takes the same trees, removes one marker at a time and expects nothing. Apart from those: `source_folder_called_build_is_left_alone`, `library_folder_of_music_is_left_alone`, `cargo_wins_over_maven`, `go_fuzz_inputs_stay`, `terraform_workspace_stays`, `python_app_folder_without_cfg_is_left_alone`, `present_categories_find_the_same`.
- [x] **Step 2: Run to verify they fail.**
- [x] **Step 3: Implement.**
- [x] **Step 4: Run tests.**
- [x] **Step 5: Commit.** `git commit -m "feat(core): Categories for more developer tools"`

---

**As built (Tasks 3 to 5), 2026-12-25:** 55 Categories, 31 of them new. Different from the tables above:

- `graphics.amd` is left out: no page of AMD, and no PC with an AMD card was looked at (R100).
- `graphics.nvidia` has `LocalLow\NVIDIA\DXCache` in place of `LocalLow\NVIDIA\PerDriverVersion\DXCache`. The first was there on a real PC; the second was not, although guides name it.
- Playwright is an entry of its own, `dev.playwright`, with the marker `INSTALLATION_COMPLETE` inside each browser. `dev.test_browsers` is Puppeteer and Cypress.
- `ai.hf_shared` needs `blobs\.huggingface-shared-blobs` and `CACHEDIR.TAG`, so a folder that is merely called `blobs` is no store.
- `ai.ollama` needs `blobs` and `manifests`, and nothing else may be in the folder but those and `manifests-v2`. `OLLAMA_MODELS` may point at a folder that holds other things too.
- Of the 24 present entries, one has a weak source: Microsoft's page for `windows.thumbnail_cache` describes the thumbnail cache but doesn't name `thumbcache_*.db`. The entry stays as it was.

### Task 4: AI models

**Files:**
- Modify: `crates/space-hunter-core/src/cleanup/{categories.toml,category.rs,find.rs,delete.rs}`

- **Notes:**
  - A new heading "AI models", after "Browsers". `ai.hf_shared` comes before `ai.hf_models`.
  - Names in the list: "Hugging Face (all, with shared files)", "Hugging Face models and datasets", "Hugging Face upload data", "Ollama models", "LM Studio models", "PyTorch downloads".
  - Symbolic links in a model's folder: the Scan counts them as nothing, and deleting removes the link, never its target. Both are present behaviour and get a test here.
  - Locks of Hugging Face (`hub\.locks`) go with `ai.hf_shared` only.

- [x] **Step 1: Write the failing tests.** `shared_store_is_one_target`, `models_are_listed_without_a_shared_store`, `a_blobs_folder_without_the_tag_is_not_a_store`, `ollama_is_all_or_nothing` (without `manifests` nothing is found), `ollama_keys_stay`, `hugging_face_token_stays`, `a_moved_store_is_found_on_its_volume`, `ai_models_are_recycled`; on Windows in `delete.rs` `deleting_a_model_leaves_what_its_links_point_to` (skips itself where links can't be made).
- [x] **Step 2: Run to verify they fail.**
- [x] **Step 3: Implement.**
- [x] **Step 4: Run tests.**
- [x] **Step 5: Commit.** `git commit -m "feat(core): Categories for downloaded AI models"`

---

### Task 5: Graphics and apps

**Files:**
- Modify: `crates/space-hunter-core/src/cleanup/{categories.toml,category.rs,find.rs}`

- **Notes:**
  - Order of the headings: Windows, Graphics, Browsers, Apps, AI models, Developer.
  - A game that runs holds its cache open, so those files are skipped and reported as locked. The description says to close games first.
  - `CachedExtensionVSIXs` of VS Code is cleaned; `User`, `Backups` and `Workspaces` beside it are not.

- [x] **Step 1: Write the failing tests.** `shader_caches_are_emptied_not_removed`, `other_folders_of_the_graphics_driver_stay`, `profile_files_are_never_targets`: made-up folders of all four apps with `Cookies`, `Network\Cookies`, `Local Storage`, `IndexedDB`, `Preferences`, `settings.json`, `User` and `Backups`, none of which may be a target or inside one; `teams_profiles_are_all_found`; `running_app_is_named` for each entry with an exe.
- [x] **Step 2: Run to verify they fail.**
- [x] **Step 3: Implement.**
- [x] **Step 4: Run tests.**
- [x] **Step 5: Commit.** `git commit -m "feat(core): Categories for shader caches and app caches"`

---

### Task 6: Looking at real folders

No code first: this decides which entries ship (R100). It only lists; nothing is deleted.

- [ ] **Step 1:** For each entry marked "look at a real one" or "assumed", find a PC, a virtual machine or a helper with the tool installed. Check the folder, the marker and the exe name, and that nothing in it is a login or setting. Write down tool, version and date in the plan's status, without names of people or folders.
- [ ] **Step 2:** `cleanup -- C: --list` of the example on the owner's PC, if the owner starts it: is every target what its Category says? Compare five by hand in Explorer.
- [ ] **Step 3:** For one entry of each heading, in a virtual machine: delete it with the app, start the tool, and see that it works and nobody is signed out. For Hugging Face do it with and without Developer Mode.
- [x] **Step 4:** Remove what couldn't be confirmed, with its tests, and add it to "Looked at and left out".
- [ ] **Step 5: Commit.** `git commit -m "fix(core): Categories as they are on real PCs"`

---

**Status (Task 6), 2026-12-25.** One PC with Windows 11 was looked at: names of files and folders only, nothing was opened or deleted. Versions were not written down.

| Seen as described | Not on that PC |
|---|---|
| DirectX, NVIDIA (driver of November 2026) and Intel shader caches | AMD |
| new Teams with its three profiles, Discord, Slack, VS Code, and their exe names | old Teams (its folder was nearly empty) |
| Go build cache (`trim.txt`) and modules, Cargo registry, Maven repository, Dart packages (`hosted`), Playwright, Puppeteer, Electron | Dart's `git`, Cypress |
| Ollama's `models` folder, but empty | Ollama with models, Hugging Face, LM Studio, PyTorch |

The caches of the apps lie right beside logins and settings, as the plan expected; only the caches are named. Project folders (.NET, Maven, Gradle, Flutter, CMake, Python, Unity, Unreal, Terraform) were not looked for. Those entries ship on the pages of their makers. Steps 2 and 3 are still to be done, by the owner or in a virtual machine.

### Task 7: A list that stays readable

> Written before the UI revamp was built. The headings by Risk Level, their sums and counts and closing them are there since 0.4.0. What is left is the second level, by group, inside a Risk Level with more than about twelve rows (R108). The drawing below shows the groups only.

**Files:**
- Modify: `crates/space-hunter-app/src/ui/{cleanup,icons}.rs`, `src/strings.rs`

```
┌───────────────────────────────┬────────┬───────────┬──────────────────┐
│ Name                          │ Risk   │ Estimate  │ What happens     │
│ > Windows           6 found   │        │   4.1 GiB │                  │
│ v AI models         2 found   │        │  61.0 GiB │                  │
│   [ ] > Ollama models         │ Review │  48.0 GiB │ Recycled         │
│   [ ] > PyTorch downloads     │ Review │  13.0 GiB │ Recycled         │
│ v Developer         9 found   │        │  35.2 GiB │                  │
└───────────────────────────────┴────────┴───────────┴──────────────────┘
```

**Notes:**
- Only what was found is listed, as now, so most people see far fewer than all 55 Categories.
- `Row::Group` gets an arrow, a count and a sum. Closing uses the existing `open` list and the existing keys (`Expand`, `Collapse`). A closed heading still says how many of its Categories are ticked: "2 ticked".
- `Row::parent` of a Finding becomes its heading, so ← on a Finding goes there.
- Order by size is a list of places in `list_rows` only. `found.findings` keeps its order, because the plan and the basket use its places. Unknown estimates come last.
- No tick on a heading: there is no "select all" except for Safe (R39).
- `group_icon` gets "Graphics", "Apps" and "AI models".
- Targets of project folders show their full path already. Nothing else changes in a row.
- For the UI revamp: this needs one scrolling list, a heading with sum, count and arrow, and room for the long descriptions in the details.

- [x] **Step 1: Write the failing tests.** `headings_show_count_and_sum`, `a_heading_can_be_closed_and_opened` (mouse and keys), `closing_a_heading_keeps_the_ticks`, `closed_headings_say_what_is_ticked`, `largest_comes_first_in_a_heading`, `ticks_follow_the_right_finding_after_sorting`, `a_heading_appears_once`, `select_all_safe_ticks_closed_headings_too`.
- [x] **Step 2: Run to verify they fail.** `nothing_is_ticked_at_first` lists all rows and has to be adapted to the headings' new cells.
- [x] **Step 3: Implement.**
- [x] **Step 4: Run tests, then the real window** with made-up data for all Categories, light and dark, narrow and wide, with the keyboard only.
- [x] **Step 5: Commit.** `git commit -m "feat(app): headings with sums in the cleanup list"`

---

**As built (Task 7), 2026-12-25:** a Risk Level with more than twelve entries has headings by group, if there are at least two. The heading that frees most comes first; "Windows settings" stays last. Entries below a heading no longer repeat its name. `group_icon` is gone since the UI revamp, so there was nothing to add. `a_heading_appears_once` is part of `headings_show_count_and_sum`, which compares the whole list. Looked at in the real window with made-up data for 17 Safe entries and a few others, not all 55 Categories: light and dark, 760 × 560 to 2000 × 1200, closing and going up with the keyboard.

### Task 8: Documents, and the whole thing once

**Files:**
- Modify: `README.md`, `CHANGELOG.md`, `GLOSSARY.md`, the spec, `docs/roadmap.md`, `CONFIG_TEMPLATE` in `config.rs`, the comment at the top of `categories.toml`

- **Notes:**
  - Glossary: "Marker: a file or folder that proves that a folder is what a Category takes it for. _Avoid_: signature, fingerprint".
  - Changelog: R106 (own rules for the same folders), R107, and braces in `requires_sibling`.
  - Config template: `requires_child` and `without_child`; its example is no longer Unity's `Library`, which is built in now.
  - Spec: the list of Categories and the confirmed rulings. Roadmap: status, and what Task 6 left out.

- [ ] **Step 1: Measure** `find` on a real drive before and after, the `.exe` against 20 MB and the start against 400 ms.
- [ ] **Step 2: Use it:** a cleanup of one Safe and one Review Category from the app's window, on data that may go, by the owner.
- [x] **Step 3: Commit.** `git commit -m "docs: more Categories"`

**As built (Task 8), 2026-12-25,** on the author's PC:

| | Target | Measured |
|---|---|---|
| `find`, 2 million made-up entries, all 55 Categories | < 1 s | 0.27 s (the old 24: 0.06 s) |
| Cleanup Plan with 10,000 targets | < 16 ms | 10 ms |
| Start, made-up drives, median of 7 | < 400 ms | 384 ms (0.4.0 in the same run: 381 ms); one of the 7 took 446 ms |
| `.exe`, x64 | < 20 MB | 19.1 MB |

Not measured on a real drive, and Step 2 is the owner's. The 24 old Categories were compared with those on `main`: the same keys and values in the same order, apart from `source`. That took the place of the test `present_categories_find_the_same`. The ARM64 file was not linked here, because this PC has no ARM64 linker; clippy passes for it, and CI builds it.

## Order

1, then 2, then 3, 4 and 5 in any order. 6 follows them, because the example makes looking easier. 7 needs only the names of the headings and can be built beside 3 to 5. 8 is last. If the UI revamp comes first, read its part on "Clean up" before Task 7.

## Done when

- CI passes for x64, ARM64 and the `fixtures` job, and the core builds and tests on macOS or Linux.
- Every new entry has sources, a tree in the tests, and a note from Task 6 that someone saw it on a real installation.
- The 24 present Categories find the same as before.
- The target of Task 1 is met on a real drive, or the figures are recorded with the reason.

## Not in this plan

What "Looked at and left out" and R102, R105 and R109 name; age limits or "keep the newest" for project folders and caches; calling a tool's own command (`hf cache prune`, `ollama rm`, `go clean`); reading manifests or project files; Categories for macOS or Linux; a way for users to share Custom Rules.
