//! The first improve.json of a project, written from the names of its files and its checks.
#![allow(dead_code, unused_imports)]

#[path = "support/worker.rs"]
mod worker;

include!("support/improve_common.rs");

impl Factory {
    /// A project with only these files, and a check for each of these commands.
    fn with(files: &[&str], checks: Value) -> Self {
        let f = Self::new();
        let app = f.root().join("app");
        fs::remove_file(f.root().join("improve.json")).unwrap();
        for name in ["code_.py", "check.py", "whole.py"] {
            fs::remove_file(app.join(name)).unwrap();
        }
        for name in files {
            let (name, text) = name.split_once('=').unwrap_or((name, "\n"));
            fs::create_dir_all(app.join(name).parent().unwrap()).unwrap();
            fs::write(app.join(name), text).unwrap();
        }
        let groups = checks
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
            .map(|(n, check)| {
                let mut group = json!({"id":format!("check-{n}"),"needs":["**"]});
                let words = |text: &Value| -> Vec<String> {
                    text.as_str()
                        .unwrap()
                        .split(' ')
                        .map(str::to_owned)
                        .collect()
                };
                match check {
                    Value::String(_) => group["run"] = json!(words(check)),
                    more => {
                        for (key, value) in more.as_object().unwrap() {
                            group[key] = match key.as_str() {
                                "run" | "first" => json!(words(value)),
                                "shell" => continue,
                                _ => value.clone(),
                            };
                        }
                    }
                }
                if let Some(shell) = check["shell"].as_str() {
                    group["run"] = json!(["sh", "-c", shell]);
                }
                group
            });
        let plan = json!({"version":1,"groups":groups.collect::<Vec<_>>()});
        fs::write(app.join("checks.json"), plan.to_string()).unwrap();
        f.commit("These files");
        f
    }
    fn drafted(&self) -> (Value, Value) {
        let said = self.json(&["improve", "draft", "app"]);
        let file = fs::read(self.root().join("improve.json")).unwrap_or_default();
        (said, serde_json::from_slice(&file).unwrap_or_default())
    }
    /// The files, tests and command of each area.
    fn areas(&self) -> Vec<String> {
        let (_, program) = self.drafted();
        let list = |row: &Value| {
            let all = row.as_array().unwrap().iter().map(|w| w.as_str().unwrap());
            all.collect::<Vec<_>>().join(" ")
        };
        let areas = program["areas"].as_array().unwrap().iter();
        let row = |a: &Value| {
            format!(
                "{}: {} | {} | {}",
                a["id"].as_str().unwrap(),
                list(&a["files"]),
                list(&a["tests"]),
                list(&a["test"])
            )
        };
        areas.map(row).collect()
    }
}

/// Each row gives the files of a project, the command of its check and the areas that come out.
#[test]
fn each_source_with_a_test_of_its_own_becomes_an_area() {
    let rows: &[(&[&str], &str, &[&str])] = &[
        (
            &[
                "sums/mean.py",
                "sums/__init__.py",
                "tests/test_mean.py",
                "tests/test_mean_2.py",
            ],
            "python3 -m unittest",
            &["mean: sums/mean.py | tests/test_mean.py | python3 -m unittest tests/test_mean.py"],
        ),
        (
            &["a/mean.py", "a/test_mean.py", "b/mean.py", "b/test_mean.py"],
            "python3 -m unittest discover -s . -p test_*.py",
            &[
                "a-mean: a/mean.py | a/test_mean.py | python3 -m unittest discover -s . -p test_mean.py",
                "b-mean: b/mean.py | b/test_mean.py | python3 -m unittest discover -s . -p test_mean.py",
            ],
        ),
        // That one looks only below its own folder.
        (
            &["a/mean.py", "a/test_mean.py", "b/rows.py", "b/test_rows.py"],
            "python3 -m unittest discover -s a",
            &[
                "mean: a/mean.py | a/test_mean.py | python3 -m unittest discover -s a -p test_mean.py",
            ],
        ),
        (
            &["src/mean.py", "tests/unit/test_mean.py"],
            "python3 -m pytest -q tests",
            &[
                "mean: src/mean.py | tests/unit/test_mean.py | python3 -m pytest -q tests/unit/test_mean.py",
            ],
        ),
        (
            &[
                "Cargo.toml",
                "src/main.rs",
                "src/read.rs",
                "src/read/line.rs",
                "src/read/tests.rs",
                "tests/read.rs",
                "tests/support/mod.rs",
            ],
            "cargo test --locked --all-targets",
            &[
                "read: src/read.rs src/read/line.rs | tests/read.rs | cargo test --test read --locked",
            ],
        ),
        (
            &[
                "Cargo.toml",
                "crates/b/Cargo.toml",
                "crates/b/src/mean/mod.rs",
                "crates/b/tests/mean.rs",
            ],
            "cargo test",
            &[
                "mean: crates/b/src/mean/mod.rs | crates/b/tests/mean.rs | cargo test --manifest-path crates/b/Cargo.toml --test mean",
            ],
        ),
        (
            &[
                "Cargo.toml",
                "src/lib.rs=#[cfg(test)]",
                "src/a/mod.rs=#[cfg(test)]",
                "src/a/b.rs=#[cfg(test)]",
                "src/a/c.rs",
                "src/bin/go.rs=#[cfg(test)]",
                "tool/Cargo.toml",
                "tool/src/row.rs=#[cfg(test)]",
            ],
            "cargo test --locked",
            &[
                "b: src/a/b.rs | src/a/b.rs | cargo test a::b:: --locked",
                "a: src/a/mod.rs | src/a/mod.rs | cargo test a:: --locked",
                "go: src/bin/go.rs | src/bin/go.rs | cargo test --bin go --locked",
                "lib: src/lib.rs | src/lib.rs | cargo test --locked",
                "row: tool/src/row.rs | tool/src/row.rs | cargo test --manifest-path tool/Cargo.toml row:: --locked",
            ],
        ),
        // Cargo takes the name of one module only, and looks for it in every program.
        (
            &[
                "Cargo.toml",
                "src/lib.rs",
                "src/mean.rs",
                "src/mean_test.rs",
                "src/rows.rs",
                "src/tests/rows_test.rs",
                "src/test_rows.rs",
                "tests/mean.rs",
                "tests/test_mean.rs",
            ],
            "cargo test --locked",
            &[
                "mean: src/mean.rs | src/mean_test.rs tests/mean.rs tests/test_mean.rs | sh -c \
                 cargo test mean_test:: --locked && cargo test --test mean --test test_mean --locked",
                "rows: src/rows.rs | src/test_rows.rs src/tests/rows_test.rs | sh -c \
                 cargo test test_rows:: --locked && cargo test tests::rows_test:: --locked",
            ],
        ),
        // Nobody finds these by the name of the file, and then Cargo says that all is well.
        (
            &[
                "Cargo.toml",
                "src/mean.rs=#[path = \"mean_test.rs\"] mod tests;",
                "src/mean_test.rs",
            ],
            "cargo test --locked",
            &["mean: src/mean.rs | src/mean_test.rs | cargo test --locked"],
        ),
        (
            &["go.mod", "sums/mean.go", "sums/mean_test.go"],
            "go test -race ./...",
            &["mean: sums/mean.go | sums/mean_test.go | go test -race ./sums"],
        ),
        (
            &[
                "package.json",
                "src/mean.ts",
                "src/mean.test.ts",
                "src/types.d.ts",
                "src/__tests__/row-sum.js",
                "src/row-sum.js",
            ],
            "npx --no-install vitest run src",
            &[
                "mean: src/mean.ts | src/mean.test.ts | npx --no-install vitest run src/mean.test.ts",
                "row_sum: src/row-sum.js | src/__tests__/row-sum.js | npx --no-install vitest run src/__tests__/row-sum.js",
            ],
        ),
        (
            &[
                "package.json={\"scripts\":{\"test\":\"node --test\"}}",
                "mean.mjs",
                "test/mean.mjs",
            ],
            "npm run test",
            &["mean: mean.mjs | test/mean.mjs | npm run test -- test/mean.mjs"],
        ),
        (
            &[
                "package.json={\"scripts\":{\"test\":\"node a.js && node b.js\"}}",
                "mean.mjs",
                "test/mean.mjs",
            ],
            "npm run test",
            &["mean: mean.mjs | test/mean.mjs | npm run test"],
        ),
        (
            &["lib/mean.rb", "spec/mean_spec.rb"],
            "bundle exec rspec",
            &["mean: lib/mean.rb | spec/mean_spec.rb | bundle exec rspec spec/mean_spec.rb"],
        ),
        // Perl runs them by their names, so a number can come first.
        (
            &[
                "Makefile.PL",
                "lib/Rows/Mean.pm",
                "lib/Rows.pm",
                "t/01-rows.t",
                "t/mean.t",
                "t/00_load.t",
            ],
            "prove -lr t",
            &[
                "rows: lib/Rows.pm | t/01-rows.t | prove -lr t/01-rows.t",
                "mean: lib/Rows/Mean.pm | t/mean.t | prove -lr t/mean.t",
            ],
        ),
        (
            &[
                "pom.xml",
                "src/main/java/a/Mean.java",
                "src/test/java/a/MeanTest.java",
            ],
            "mvn -q verify",
            &["mean: src/main/java/a/Mean.java | src/test/java/a/MeanTest.java | mvn -q verify"],
        ),
        (
            &[
                "pom.xml",
                "core/pom.xml",
                "core/src/main/java/a/Mean.java",
                "core/src/test/java/a/MeanTest.java=class MeanTest {}\n",
            ],
            "./mvnw -B test",
            &[
                "mean: core/src/main/java/a/Mean.java | core/src/test/java/a/MeanTest.java | \
               ./mvnw -B test -Dtest=MeanTest -Dsurefire.failIfNoSpecifiedTests=false -pl core -am",
            ],
        ),
        (
            &[
                "build.gradle.kts",
                "src/main/kotlin/a/Rows.kt",
                "src/test/kotlin/a/RowsTest.kt=class RowsTest\n",
                "web/api/build.gradle.kts",
                "web/api/src/main/kotlin/a/Mean.kt",
                "web/api/src/test/kotlin/a/MeanTest.kt=class MeanTest\n",
                "web/api/src/test/kotlin/b/MeanSpec.kt=class MeanSpec\n",
            ],
            "gradle test --no-daemon",
            &[
                "rows: src/main/kotlin/a/Rows.kt | src/test/kotlin/a/RowsTest.kt | \
                 gradle :test --tests RowsTest --no-daemon",
                "mean: web/api/src/main/kotlin/a/Mean.kt | web/api/src/test/kotlin/a/MeanTest.kt \
                 web/api/src/test/kotlin/b/MeanSpec.kt | gradle :web:api:test --tests MeanTest \
                 --tests MeanSpec --no-daemon",
            ],
        ),
        (
            &[
                "build.sbt",
                "src/main/scala/Mean.scala",
                "src/test/scala/MeanSpec.scala=class MeanSpec\n",
            ],
            "sbt test",
            &[
                "mean: src/main/scala/Mean.scala | src/test/scala/MeanSpec.scala | \
               sbt testOnly *MeanSpec",
            ],
        ),
        (
            &[
                "Sums.sln",
                "src/Mean.cs",
                "tests/MeanTests.cs=class MeanTests {}\n",
            ],
            "dotnet test",
            &["mean: src/Mean.cs | tests/MeanTests.cs | \
               dotnet test --filter FullyQualifiedName~MeanTests"],
        ),
        (
            &[
                "Package.swift",
                "Sources/Sums/Mean.swift",
                "Tests/SumsTests/MeanTests.swift=class MeanTests {}\n",
            ],
            "swift test",
            &[
                "mean: Sources/Sums/Mean.swift | Tests/SumsTests/MeanTests.swift | \
               swift test --filter MeanTests",
            ],
        ),
        (
            &["mix.exs", "lib/sums/mean.ex", "test/sums/mean_test.exs"],
            "mix test",
            &[
                "mean: lib/sums/mean.ex | test/sums/mean_test.exs | mix test test/sums/mean_test.exs",
            ],
        ),
        (
            &[
                "CMakeLists.txt",
                "include/sums/mean.h",
                "src/mean.cpp",
                "src/rows.c",
                "src/rows.h",
                "tests/mean_test.cpp",
                "tests/rows_test.c",
            ],
            "make test",
            &[
                "mean: include/sums/mean.h src/mean.cpp | tests/mean_test.cpp | make test",
                "rows: src/rows.c src/rows.h | tests/rows_test.c | make test",
            ],
        ),
        (
            &["deno.json", "src/mean.ts", "src/mean_test.ts"],
            "deno test",
            &["mean: src/mean.ts | src/mean_test.ts | deno test src/mean_test.ts"],
        ),
        (
            &["pubspec.yaml", "lib/mean.dart", "test/mean_test.dart"],
            "flutter test",
            &["mean: lib/mean.dart | test/mean_test.dart | flutter test test/mean_test.dart"],
        ),
        // A package of many runs its own tests, and builds what it needs.
        (
            &[
                "libs/core/pyproject.toml",
                "libs/core/src/core/mean.py",
                "libs/core/tests/test_mean.py",
                "libs/testkit/pyproject.toml",
                "libs/testkit/src/testkit/rows.py",
                "libs/testkit/tests/test_rows.py",
            ],
            "python3 -m pytest -c libs/testkit/pyproject.toml libs/testkit -o pythonpath=src",
            &[
                "rows: libs/testkit/src/testkit/rows.py | libs/testkit/tests/test_rows.py | \
                 python3 -m pytest -c libs/testkit/pyproject.toml -o pythonpath=src \
                 libs/testkit/tests/test_rows.py",
            ],
        ),
        (
            &[
                "Cargo.toml",
                "crates/b/Cargo.toml",
                "crates/b/src/mean.rs",
                "crates/b/src/rows.rs=#[cfg(test)]",
                "crates/b/tests/mean.rs",
            ],
            "cargo test --workspace --locked",
            &[
                "mean: crates/b/src/mean.rs | crates/b/tests/mean.rs | \
                 cargo test --manifest-path crates/b/Cargo.toml --test mean --locked",
                "rows: crates/b/src/rows.rs | crates/b/src/rows.rs | \
                 cargo test --manifest-path crates/b/Cargo.toml rows:: --locked",
            ],
        ),
        (
            &[
                "package.json={\"scripts\":{\"test\":\"npm test --workspaces\"}}",
                "packages/a/package.json={\"scripts\":{\"test\":\"node --test\"}}",
                "packages/a/mean.mjs",
                "packages/a/test/mean.mjs",
                "packages/b/package.json={\"scripts\":{\"test\":\"node a.js && node b.js\"}}",
                "packages/b/rows.mjs",
                "packages/b/test/rows.mjs",
            ],
            "npm run test",
            &[
                "mean: packages/a/mean.mjs | packages/a/test/mean.mjs | \
                 npm --prefix packages/a run test -- test/mean.mjs",
                "rows: packages/b/rows.mjs | packages/b/test/rows.mjs | npm run test",
            ],
        ),
        // Tests that fail already stay out.
        (
            &[
                "package.json={\"scripts\":{\"test\":\"vitest run\"}}",
                "src/mean.ts",
                "src/mean.test.ts",
            ],
            "npm run test -- --exclude=src/rows.test.ts",
            &["mean: src/mean.ts | src/mean.test.ts | \
               npm run test -- --exclude=src/rows.test.ts src/mean.test.ts"],
        ),
        (
            &["pyproject.toml", "src/mean.py", "tests/test_mean.py"],
            "python3 -m pytest --deselect=tests/test_rows.py::test_old",
            &["mean: src/mean.py | tests/test_mean.py | \
               python3 -m pytest --deselect=tests/test_rows.py::test_old tests/test_mean.py"],
        ),
        (
            &["lib/mean.rb", "test/mean_test.rb"],
            "rake test",
            &["mean: lib/mean.rb | test/mean_test.rb | rake test TEST=test/mean_test.rb"],
        ),
    ];
    for (files, check, areas) in rows {
        let f = Factory::with(files, json!(["python3 lint.py", check]));
        assert_eq!(f.areas(), *areas, "{files:?}");
    }
}

#[test]
fn what_a_check_says_about_one_test_and_about_its_packages_goes_along() {
    let files = [
        "package.json",
        "ui/mean.ts",
        "ui/mean.spec.ts",
        "ui/rows.ts",
        "ui/rows.test.ts",
        "ui/rows.spec.ts",
    ];
    let each =
        json!({"each":"ui/{name}.spec.ts","run":"npx playwright test {name}","first":"npm ci"});
    let f = Factory::with(&files, json!(["npx eslint .", each]));
    let (said, program) = f.drafted();
    assert_eq!(
        program["areas"][0]["test"],
        json!(["sh", "-c", "npm ci && npx playwright test mean"])
    );
    // One of its two tests is run by no check, so a change there would not be checked.
    assert_eq!(
        said["left_out"],
        json!([{"files":["ui/rows.ts"],"why":"No check in checks.json runs its tests"}])
    );
}

#[test]
fn a_check_for_each_of_many_packages_runs_just_the_tests_of_an_area() {
    let files = [
        "libs/core/pyproject.toml",
        "libs/core/src/core/mean.py",
        "libs/core/tests/test_mean.py",
        "libs/testkit/pyproject.toml",
        "libs/testkit/src/testkit/rows.py",
        "libs/testkit/tests/test_rows.py",
    ];
    let each = json!({"each":"libs/{name}/pyproject.toml","needs":["libs/{name}/**"],
        "run":"python3 -m pytest -c libs/{name}/pyproject.toml libs/{name}"});
    assert_eq!(
        Factory::with(&files, json!([each])).areas(),
        [
            "mean: libs/core/src/core/mean.py | libs/core/tests/test_mean.py | \
             python3 -m pytest -c libs/core/pyproject.toml libs/core/tests/test_mean.py",
            "rows: libs/testkit/src/testkit/rows.py | libs/testkit/tests/test_rows.py | \
             python3 -m pytest -c libs/testkit/pyproject.toml libs/testkit/tests/test_rows.py",
        ]
    );
}

#[test]
fn a_check_of_other_tests_or_of_another_folder_is_passed_over() {
    let f = Factory::with(
        &[
            "Cargo.toml",
            "src/row.rs=#[cfg(test)]",
            "app/Cargo.toml",
            "app/src/view.rs=#[cfg(test)]",
            "site/mean.mjs",
            "site/mean.test.mjs",
            "site/rows.mjs",
            "site/rows.test.mjs",
        ],
        json!([
            "python3 tests/build.py run all",
            "node --test site/rows.test.mjs",
            "node --test site/page.test.mjs site/mean.test.mjs",
            {"shell":"cd app && cargo clippy && cargo test"},
        ]),
    );
    let (said, _) = f.drafted();
    let areas: Vec<_> = said["areas"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["test"].as_str().unwrap())
        .collect();
    assert_eq!(
        areas,
        [
            "node --test site/mean.test.mjs",
            "node --test site/rows.test.mjs",
            "sh -c 'cd app && cargo clippy && cargo test'"
        ]
    );
    assert_eq!(
        said["left_out"],
        json!([{"files":["src/row.rs"],"why":"No check in checks.json runs its tests"}])
    );
}

#[test]
fn of_too_many_sources_those_that_changed_last_are_taken() {
    let names: Vec<_> = (0..257)
        .flat_map(|n| [format!("s{n}.py"), format!("test_s{n}.py")])
        .collect();
    let names: Vec<_> = names.iter().map(String::as_str).collect();
    let f = Factory::with(&names, json!(["python3 -m unittest"]));
    for name in names.iter().filter(|name| **name != "s7.py") {
        fs::write(f.root().join("app").join(name), "new = 1\n").unwrap();
    }
    f.commit("All but one");
    let (said, program) = f.drafted();
    assert_eq!(program["areas"].as_array().unwrap().len(), 256);
    assert_eq!(
        said["left_out"],
        json!([{"files":["s7.py"],
        "why":"A program has at most 256 areas, and these were changed longest ago"}])
    );
}

/// It compared each test with each source, and each source without a test with all that have one.
/// With 42,000 files that did not end.
#[test]
fn many_packages_take_seconds_and_few_lines() {
    let names: Vec<_> = (0..250)
        .flat_map(|n| {
            let source = move |m| format!("libs/p{n}/src/p{n}_m{m}.py=a = 1 < 2 < 3\n");
            let test = move |m| format!("libs/p{n}/tests/test_p{n}_m{m}.py");
            (0..22).map(source).chain((0..3).map(test))
        })
        .collect();
    let names: Vec<_> = names.iter().map(String::as_str).collect();
    let f = Factory::with(&names, json!(["python3 -m pytest"]));
    let began = Instant::now();
    let (said, program) = f.drafted();
    let took = began.elapsed();
    assert!(took < Duration::from_secs(12), "{took:?}");
    let areas = program["areas"].as_array().unwrap();
    assert_eq!(areas.len(), 256);
    // Those with a test come first.
    assert!(areas.iter().all(|area| area["read"].is_null()));
    let left = said["left_out"].as_array().unwrap();
    assert_eq!(left.len(), 1, "{said}");
    assert_eq!(left[0]["files"].as_array().unwrap().len(), 20);
    assert_eq!(left[0]["more"], 250 * 22 - 256 - 20);
}

#[test]
fn a_first_program_can_be_run_and_is_never_written_over() {
    let f = Factory::with(
        &[
            "mean.py=def mean(rows):\n    return sum(rows) / len(rows)\n",
            "test_mean.py=import unittest\nfrom mean import mean\nclass Mean(unittest.TestCase):\n    def test_two(self):\n        self.assertEqual(mean([1, 3]), 2)\n",
            "rows.py",
            "test_all.py",
        ],
        json!([format!("{PYTHON} -m unittest")]),
    );
    // Not committed, so the loop would not see it.
    fs::write(f.root().join("app/late.py"), "").unwrap();
    fs::write(f.root().join("app/test_late.py"), "").unwrap();
    let said = f.json(&[
        "improve",
        "draft",
        "app",
        "--aim",
        "Small, exact sums.",
        "--budget",
        "4",
    ]);
    assert_eq!(said["status"], "written");
    assert_eq!(
        said["left_out"],
        json!([
            {"files":["test_all.py"],"why":"No source has the name of this test"},
            {"files":["rows.py"],"why":"No test has the name of this source, so no change there could prove itself"},
        ])
    );
    let file = f.root().join("improve.json");
    let text = fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("\"repo\": \"app\",\n  \"aim\": \"Small, exact sums.\""),
        "{text}"
    );
    assert!(text.contains("\"budget\": 4"), "{text}");

    let plan = f
        .json(&["improve", "run", "improve.json", "--plan"])
        .to_string();
    assert!(plan.contains("mean.py") && !plan.contains("late"), "{plan}");

    let again = f.run(&["improve", "draft", "app"]);
    assert!(!again.status.success());
    assert!(String::from_utf8_lossy(&again.stderr).contains("already here"));
    assert_eq!(fs::read_to_string(&file).unwrap(), text);
}

#[test]
fn a_small_project_is_one_area_and_one_without_tests_or_checks_gets_a_word() {
    let small = Factory::with(
        &["Cargo.toml", "src/lib.rs", "src/row.rs", "tests/all.rs"],
        json!(["cargo test"]),
    );
    assert_eq!(
        small.areas(),
        ["app: src/lib.rs src/row.rs | tests/all.rs | cargo test --test all"]
    );

    let bare = Factory::with(&["mean.py"], json!(["python3 -m unittest"]));
    let (said, program) = bare.drafted();
    assert_eq!(
        (&said["status"], &program),
        (&json!("nothing found"), &Value::Null)
    );

    bare.git(&["rm", "-q", "checks.json"]);
    bare.commit("No checks");
    let out = bare.run(&["improve", "draft", "app"]);
    let said = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(
        !out.status.success() && said.contains("spool check --write"),
        "{said}"
    );
}

#[test]
fn a_program_lies_beside_its_pool_and_status_says_what_it_is_for() {
    let f = Factory::with(
        &["mean.py", "test_mean.py"],
        json!([format!("{PYTHON} -m unittest")]),
    );
    let home = f.root().join("home");
    fs::create_dir(&home).unwrap();
    fs::copy(f.root().join("pool.json"), home.join("pool.json")).unwrap();
    let pool = ["--pool", "home/pool.json"];
    let spool = |args: &[&str]| f.json(&[&pool[..], args].concat());
    assert_eq!(spool(&["improve", "status"])["program"], Value::Null);
    spool(&[
        "improve",
        "draft",
        "app",
        "--aim",
        "Exact sums.",
        "--budget",
        "8",
    ]);
    assert!(!f.root().join("improve.json").exists());

    // Wherever somebody calls it, it is for the same project.
    let app = f.root().join("app").canonicalize().unwrap();
    let program = &spool(&["improve", "status"])["program"];
    assert_eq!(program["repo"], json!(app));
    assert_eq!(
        (&program["aim"], &program["areas"], &program["budget"]),
        (&json!("Exact sums."), &json!(1), &json!(8))
    );
    assert_eq!(program["why"], Value::Null, "{program}");

    let mut one: Value =
        serde_json::from_slice(&fs::read(home.join("pool.json")).unwrap()).unwrap();
    one["resources"]["bob"]["group"] = json!("ann");
    fs::write(home.join("pool.json"), one.to_string()).unwrap();
    let why = spool(&["improve", "status"])["program"]["why"].clone();
    assert!(why.as_str().unwrap().contains("at least two"), "{why}");
}

/// `=X` stands for code that a fault can be put into.
#[test]
fn a_source_without_a_test_is_an_area_too_where_the_place_of_its_first_one_is_known() {
    let rows: &[(&[&str], &str, &[&str])] = &[
        (
            &[
                "sums/mean.py",
                "tests/test_mean.py",
                "sums/rows.py=X",
                "sums/names.py",
                "sums/in/cell.py=X",
            ],
            "pytest -q",
            &[
                "mean: sums/mean.py | tests/test_mean.py | pytest -q tests/test_mean.py",
                "cell: sums/in/cell.py | tests/in/test_cell.py | pytest -q tests/in/test_cell.py",
                "rows: sums/rows.py | tests/test_rows.py | pytest -q tests/test_rows.py",
            ],
        ),
        // Most of the others decide.
        (
            &[
                "a/one.py",
                "a/b/two.py",
                "a/b/three.py",
                "tests/test_one.py",
                "tests/test_two.py",
                "tests/b/test_three.py",
                "tests/test_four.py",
                "a/b/four.py",
                "a/b/rows.py=X",
            ],
            "pytest",
            &[
                "four: a/b/four.py | tests/test_four.py | pytest tests/test_four.py",
                "three: a/b/three.py | tests/b/test_three.py | pytest tests/b/test_three.py",
                "two: a/b/two.py | tests/test_two.py | pytest tests/test_two.py",
                "one: a/one.py | tests/test_one.py | pytest tests/test_one.py",
                "rows: a/b/rows.py | tests/test_rows.py | pytest tests/test_rows.py",
            ],
        ),
        (
            &[
                "package.json",
                "src/mean.ts",
                "src/mean.test.ts",
                "src/view/row.tsx=X",
                "src/index.ts",
            ],
            "npx --no-install vitest run",
            &[
                "mean: src/mean.ts | src/mean.test.ts | npx --no-install vitest run src/mean.test.ts",
                "row: src/view/row.tsx | src/view/row.test.ts | npx --no-install vitest run src/view/row.test.ts",
            ],
        ),
        (
            &[
                "go.mod",
                "mean/mean.go",
                "mean/mean_test.go",
                "rows/rows.go=X",
            ],
            "go test ./...",
            &[
                "mean: mean/mean.go | mean/mean_test.go | go test ./mean",
                "rows: rows/rows.go | rows/rows_test.go | go test ./rows",
            ],
        ),
        // Without any test, the language says where the first one goes.
        (
            &["go.mod", "rows/rows.go=X", "rows/names.go"],
            "go test ./...",
            &["rows: rows/rows.go | rows/rows_test.go | go test ./rows"],
        ),
        (
            &["package.json", "src/rows.mjs=X", "src/names.js"],
            "node --test",
            &["rows: src/rows.mjs | src/rows.test.mjs | node --test src/rows.test.mjs"],
        ),
        (
            &[
                "rows.py=X",
                "sums/__init__.py",
                "sums/cell.py=X",
                "tool/run.py=X",
            ],
            "sh -c python3_-m_unittest_||_test_$?_-eq_5",
            &[
                "rows: rows.py | test_rows.py | python3 -m unittest test_rows.py",
                "cell: sums/cell.py | sums/test_cell.py | python3 -m unittest sums/test_cell.py",
            ],
        ),
        // In Rust they stand in the source.
        (
            &[
                "Cargo.toml",
                "src/lib.rs",
                "src/mean.rs=#[cfg(test)] mod tests {}\n",
                "src/rows/mod.rs=X",
                "src/names.rs",
            ],
            "cargo test --locked",
            &[
                "mean: src/mean.rs | src/mean.rs | cargo test mean:: --locked",
                "rows: src/rows/mod.rs | src/rows/mod.rs | cargo test rows:: --locked",
            ],
        ),
        // In these a file is no test before somebody says so, and here no test shows where.
        (
            &[
                "CMakeLists.txt",
                "src/mean.cpp",
                "tests/mean_test.cpp",
                "src/rows.cpp=X",
                "tool/run.py=X",
            ],
            "make test",
            &["mean: src/mean.cpp | tests/mean_test.cpp | make test"],
        ),
    ];
    for (files, check, wanted) in rows {
        let text = |name: &&str| name.replace("=X", "=ok = a < 1 or b > 2\n");
        let files: Vec<_> = files.iter().map(text).collect();
        let files: Vec<_> = files.iter().map(String::as_str).collect();
        let check = match check.strip_prefix("sh -c ") {
            Some(script) => json!({"shell": script.replace('_', " ")}),
            None => json!(check),
        };
        let f = Factory::with(&files, json!([check]));
        assert_eq!(f.areas(), *wanted, "{files:?}");
    }
    let f = Factory::with(
        &[
            "sums/mean.py",
            "tests/test_mean.py",
            "sums/rows.py=ok = a < 1 or b > 2\n",
            "sums/names.py",
        ],
        json!(["pytest -q"]),
    );
    let (said, program) = f.drafted();
    assert_eq!(program["areas"][1]["read"], json!(["tests/test_mean.py"]));
    let left = said["left_out"].to_string();
    assert!(
        left.contains("sums/names.py") && !left.contains("sums/rows.py"),
        "{said}"
    );
}
