//! Puts the pages of `docs/` into the program. So a new page is its file and its
//! line in the index, and nothing here has to know its name.
use std::{env, fs, io, path::Path};

fn main() -> io::Result<()> {
    println!("cargo:rerun-if-changed=docs");
    let index = fs::read_to_string("docs/README.md")?;
    let mut names = vec![];
    for file in fs::read_dir("docs")? {
        let file = file?.file_name().into_string().unwrap();
        names.extend(file.strip_suffix(".md").map(str::to_owned));
    }
    names.retain(|name| name != "README");
    names.sort();
    // In the order of the index. A page that is not in there yet comes last.
    names.sort_by_key(|name| index.find(&format!("({name}.md")).unwrap_or(index.len()));
    let page = |name| {
        format!(
            "({name:?}, include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/docs/{name}.md\"))),\n"
        )
    };
    let pages: String = names.iter().map(page).collect();
    let out = env::var("OUT_DIR").unwrap();
    fs::write(Path::new(&out).join("docs.rs"), format!("&[{pages}]"))
}
