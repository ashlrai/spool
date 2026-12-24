# A software factory for game development

Use your coding agents and computers for a game's code, tools, tests and builds.
Give each job a clear goal and a check. Spool finds an agent, checks its change
and keeps it as a patch for you to review.

Spool does not include a game engine or an engine-specific adapter. The examples below
describe how to bring your own engine and project checks, not games or engine workflows
that Spool has tested. You decide what the game should feel like, what assets may be
used and which builds may ship.

## Start with one thing you can check

A game is not a collection of green tests. Start where a test can tell the difference
between a good and a bad change. For example:

- A save and load bug: a small, synthetic save returns the same inventory and
  progress after a round trip.
- A gameplay rule: a fixed seed and an input sequence always lead to the expected
  result in the part of the simulation you can make deterministic.
- An asset import or developer tool: an existing fixture produces the expected
  data, with valid paths, and never changes its source assets.
- A broken build: the project builds or exports on a named target, using the
  installed engine and the SDK version the project expects.

Name only the files the job may change. Keep the expected result and the check
outside the agent's writable files where possible. Run that check before the
work starts and after it ends. A repair needs a check that fails before the
change and passes without changing what it measures. A passing command is not a
human playtest.

If Spool is already installed, run `spool up spool-demo` to try [the first proven
change](start.md) without a game engine or account. Then [give out a job](queue.md) in a copy of your game
repository that you trust, with an existing project test or build command for
its verification.

## Use your own engine and tests

These tools have their own documented command lines. Use the installed engine
version, project test suite and approved build host that you already work with.
Give Spool a command your team knows how to run. Do not install an engine, change
a license or contact a new service just to try the guide.

| Engine or framework | A project-owned check to start with |
| --- | --- |
| [Godot](https://docs.godotengine.org/en/stable/tutorials/editor/command_line_tutorial.html) | A headless project check or export using an existing export preset and installed export templates. Godot's own unit-test flag requires an engine build with tests enabled; it is not a test runner for your game. |
| [Unity](https://docs.unity.com/en-us/engine/6000.0/manual/unity-editor/command-line-arguments/editor) | The project's [Unity Test Framework](https://docs.unity3d.com/Packages/com.unity.test-framework@1.4/manual/reference-command-line.html) tests in batch mode, or its own build script, on a host with the required Editor, license and modules. |
| [Unreal Engine](https://dev.epicgames.com/documentation/en-us/unreal-engine/run-automation-tests-in-unreal-engine) | A named Automation Test on the installed Editor or Client. The [Automation Tool](https://dev.epicgames.com/documentation/en-us/unreal-engine/build-operations-cooking-packaging-deploying-and-running-projects-in-unreal-engine) can build and package on a host with the right SDKs; keep deployment outside the check. |
| [LÖVE](https://love2d.org/wiki/Getting_Started) | A project-owned Lua logic test or a planned launch of a local sample. The command-line launcher runs the game; a successful launch alone does not prove gameplay correctness. |

[Checks](checks.md) keep the command, the inputs it reads and its tool versions
together. On an unfamiliar repository, `spool check --write --list` shows the
commands it finds without running them. Read the commands and their scripts
before approving any. Your team can add an engine-specific check of its own.

## Keep the playtest and the release in your hands

Builds, render tests and asset imports have different needs. A headless check
cannot judge how a scene looks. A GPU or a particular SDK may be needed for a
visual test or platform export; only use a host where those requirements have
actually been verified.

Keep licensed assets, secrets, player data and store publishing credentials out
of a sample and out of work that does not need them. Use an approved project
copy and review [the sandbox](sandbox.md), [accounts and resources](all-in.md)
and [what may use your own tools](providers.md#let-an-agent-use-its-own-tools).

Have a person review the controls, feel, art, sound and performance on the real
target devices. Review the patch and its evidence before you merge. Store
submission and production release are separate decisions.

[Get Spool](releases.md), [read the setup instructions for agents](../site/llms.txt),
or [give your first job](queue.md).
