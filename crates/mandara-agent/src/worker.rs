//! `mandara-agent worker`: one request in, newline-delimited events out.

use super::{Engine, Event, MAX_QUERY_BYTES, compiler, embeddings, models};
use anyhow::{Result, ensure};
use mandara_services::command_agent::{MAX_WIRE_BYTES, Request, decode};
use std::{
    io::{Read, Write},
    sync::atomic::AtomicBool,
    time::Instant,
};

pub use mandara_services::command_agent::WORKER_SUBCOMMAND as SUBCOMMAND;

/// Flush one bounded-protocol event so retrieval can appear before compilation.
fn emit(event: &Event) -> Result<()> {
    let mut out = std::io::stdout().lock();
    serde_json::to_writer(&mut out, event)?;
    writeln!(out)?;
    out.flush()?;
    Ok(())
}

/// Reads the whole request (the shell closes stdin after it), refusing one
/// from a shell that speaks another protocol.
fn read_request(input: impl Read) -> Result<Request> {
    let mut bytes = Vec::new();
    input.take(MAX_WIRE_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= MAX_WIRE_BYTES, "agent request too large");
    let request = decode(&bytes)?;
    ensure!((request.prepare_index || !request.query.trim().is_empty()) && request.query.len() <= MAX_QUERY_BYTES, "invalid agent query");
    ensure!(!request.catalog.is_empty(), "empty command catalog");
    Ok(request)
}

/// Serves one request. Every failure becomes an `Error` event for the shell;
/// only a broken output pipe is an error here.
pub fn main() -> Result<()> {
    let result = (|| {
        let request = read_request(std::io::stdin().lock())?;
        serve(&request)
    })();
    if let Err(error) = result {
        emit(&Event::Error { message: format!("{error:#}") })?;
    }
    Ok(())
}

fn serve(request: &Request) -> Result<()> {
    let cancel = AtomicBool::new(false);
    models::check(&models::ROUTER, request.prepare_index, &cancel)?;
    let mut embedder = embeddings::Embedder::load()?;
    let vectors = embeddings::index(&mut embedder, &request.catalog)?;
    if request.prepare_index {
        return emit(&Event::Ready { actions: vec![], words: vec![], inference_ms: 0.0 });
    }
    // Only translation or clause planning needs the compiler before
    // retrieval; a single English request ranks first, as with FunctionGemma.
    let plans = request.engine == Engine::Qwen && request.preferred_command.is_none() && compiler::plans(&request.query);
    let mut compiler = if plans {
        models::check(models::compiler(request.engine), false, &cancel)?;
        Some(compiler::Compiler::load(request.engine)?)
    } else {
        None
    };
    let start = Instant::now();
    let queries = if let Some(compiler) = &mut compiler {
        compiler.retrieval_queries(&request.query)?
    } else {
        vec![request.query.clone()]
    };
    let rankings = queries
        .iter()
        .map(|q| Ok(embeddings::ranking(&embedder.embed(q, true)?, &vectors)))
        .collect::<Result<Vec<_>>>()?;
    let matches = embeddings::retrieve_clauses(&rankings, &request.catalog);
    let selected = queries
        .iter()
        .zip(&rankings)
        .map(|(query, ranked)| {
            if let Some(path) = &request.preferred_command {
                return request
                    .catalog
                    .iter()
                    .find(|command| command.path == *path)
                    .map(|command| vec![command])
                    .ok_or_else(|| anyhow::anyhow!("selected command is no longer available"));
            }
            super::selection::candidates(
                query,
                ranked.iter().map(|(index, _)| &request.catalog[*index]).filter(|command| matches.iter().any(|m| m.command.path == command.path)),
            )
        })
        .collect::<Result<Vec<_>>>();
    emit(&Event::Matches {
        matches,
        retrieval_ms: start.elapsed().as_secs_f64() * 1000.0,
    })?;
    let selected = selected?;
    drop((embedder, vectors, rankings));
    let mut compiler = match compiler {
        Some(compiler) => compiler,
        None => {
            models::check(models::compiler(request.engine), false, &cancel)?;
            compiler::Compiler::load(request.engine)?
        }
    };
    let result = compiler.compile_candidates(&queries, &selected)?;
    emit(&result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mandara_services::command_agent::{catalog::Command, encode};

    fn request(query: &str) -> Request {
        Request { query: query.into(), catalog: vec![Command { path: "theme mode".into(), summary: "Theme".into(), args: vec![], examples: vec![] }], engine: Engine::FunctionGemma, prepare_index: false, preferred_command: None }
    }

    #[test]
    fn requests_are_bounded_tagged_and_validated() {
        let mut bytes = Vec::new();
        encode(&request("dark mode"), &mut bytes).unwrap();
        assert_eq!(read_request(bytes.as_slice()).unwrap().query, "dark mode");
        // Another protocol, an empty query, an empty catalog, or more than
        // the wire limit: refused before any model is touched.
        let mut other: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        other["protocol"] = (mandara_version::companions::AGENT.protocol + 1).into();
        assert!(read_request(other.to_string().as_bytes()).is_err());
        let mut empty = Vec::new();
        encode(&request("  "), &mut empty).unwrap();
        assert!(read_request(empty.as_slice()).is_err());
        let mut none = Vec::new();
        encode(&Request { catalog: vec![], ..request("dark") }, &mut none).unwrap();
        assert!(read_request(none.as_slice()).is_err());
        let huge = vec![b' '; MAX_WIRE_BYTES + 1];
        assert!(read_request(huge.as_slice()).err().unwrap().to_string().contains("too large"));
    }
}
