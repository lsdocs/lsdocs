//! Formulas of a site, through the `lsdocs` binary.
#![cfg(all(feature = "parser-myst", feature = "render-html"))]
#![allow(clippy::unwrap_used)]

use std::process::Command;

/// A formula that the renderer does not know is a warning with its place,
/// and the page shows its LaTeX.
#[test]
fn a_formula_that_is_not_known() {
    let dir = std::env::temp_dir().join(format!("lsdocs-test-math-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("docs")).unwrap();
    let write = |path: &str, text: &str| std::fs::write(dir.join(path), text).unwrap();
    write(
        "lsdocs.toml",
        "[[plugins]]\nname = \"markdown\"\nbuiltin = \"parser-myst\"\n\
         [[plugins]]\nname = \"html\"\nbuiltin = \"render-html\"\n",
    );
    write(
        "docs/index.md",
        "# Home\n\nThe area $x^2$.\n\nWater is $\\ce{H2O}$.\n",
    );
    let output = Command::new(env!("CARGO_BIN_EXE_lsdocs"))
        .arg("build")
        .current_dir(&dir)
        .env_remove("LSDOCS_LOG")
        .output()
        .unwrap();
    let html = std::fs::read_to_string(dir.join("site/index.html")).unwrap();
    let _ = std::fs::remove_dir_all(&dir);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr
            .contains("warning[math]: index.md:5:10: formula not typeset: unknown command `\\ce`"),
        "{stderr}"
    );
    assert!(html.contains("<msup><mi>x</mi><mn>2</mn></msup>"), "{html}");
    assert!(html.contains("\\ce{H2O}</code>"), "{html}");
}
