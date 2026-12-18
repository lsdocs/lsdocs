//! `lsdocs-lsp-gen MODEL OUT`: writes the language server's LSP types,
//! generated from the meta model at `MODEL`, to `OUT` (`nur gen lsp`).

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [model, out] = args.as_slice() else {
        eprintln!("usage: lsdocs-lsp-gen MODEL OUT");
        return ExitCode::from(2);
    };
    let result = std::fs::read_to_string(model)
        .map_err(|e| format!("{model}: {e}"))
        .and_then(|text| lsdocs_lsp_gen::generate(&text))
        .and_then(|code| std::fs::write(out, code).map_err(|e| format!("{out}: {e}")));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("lsdocs-lsp-gen: {e}");
            ExitCode::FAILURE
        }
    }
}
