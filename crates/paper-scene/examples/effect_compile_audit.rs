use paper_scene::model::{self, Properties};
use paper_scene::pkg::Package;
use paper_scene::shader::{self, Stage};
use std::path::{Path, PathBuf};

fn main() {
    let root = std::env::args().nth(1).expect("scene directory or workshop root");
    let root = Path::new(&root);
    let dirs: Vec<PathBuf> = if root.join("project.json").is_file() {
        vec![root.to_path_buf()]
    } else {
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(root)
            .expect("workshop root")
            .flatten()
            .map(|entry| entry.path())
            .filter(|dir| {
                std::fs::read(dir.join("project.json"))
                    .ok()
                    .and_then(|bytes| paper_scene::json::parse(&bytes).ok())
                    .and_then(|project| {
                        project
                            .get("type")
                            .and_then(|v| v.as_str())
                            .map(|t| t.eq_ignore_ascii_case("scene"))
                    })
                    .unwrap_or(false)
            })
            .collect();
        dirs.sort();
        dirs
    };
    let backend = if paper_scene::hlsl::available() { "hlsl/dxc" } else { "glsl" };
    let mut scenes = 0usize;
    let mut passes = 0usize;
    let mut failures = 0usize;
    let mut failed_passes: Vec<(String, String)> = Vec::new();
    for dir in dirs {
        let Some(pkg_path) = std::fs::read_dir(&dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .find(|path| path.extension().is_some_and(|ext| ext == "pkg"))
        else {
            continue;
        };
        let Ok(pkg) = Package::open(&pkg_path) else { continue };
        let Ok(model) = model::load_from_dir_with(&pkg, &dir, &Properties::new()) else {
            println!("LOAD-FAIL {}", dir.file_name().unwrap_or_default().to_string_lossy());
            continue;
        };
        scenes += 1;
        for layer in &model.layers {
            for effect in &layer.effects {
                for pass in &effect.passes {
                    passes += 1;
                    let result = if let Some(pair) = &pass.hlsl
                        && paper_scene::hlsl::available()
                    {
                        paper_scene::hlsl::compile(&pair.vertex, Stage::Vertex, &pass.name)
                            .and_then(|_| {
                                paper_scene::hlsl::compile(
                                    &pair.fragment,
                                    Stage::Fragment,
                                    &pass.name,
                                )
                            })
                    } else {
                        shader::compile(&pass.vertex.source, Stage::Vertex, &pass.name).and_then(
                            |_| shader::compile(&pass.fragment.source, Stage::Fragment, &pass.name),
                        )
                    };
                    if let Err(error) = result {
                        failures += 1;
                        let first =
                            format!("{error:#}").lines().take(3).collect::<Vec<_>>().join(" | ");
                        failed_passes.push((pass.name.clone(), first));
                    }
                }
            }
        }
    }
    println!("backend={backend} scenes={scenes} passes={passes} failures={failures}");
    let mut by_effect: std::collections::BTreeMap<String, (usize, String)> =
        std::collections::BTreeMap::new();
    for (name, err) in &failed_passes {
        let entry = by_effect.entry(name.clone()).or_insert((0, err.clone()));
        entry.0 += 1;
    }
    for (name, (count, err)) in by_effect {
        println!("FAIL x{count} {name}: {err}");
    }
}
