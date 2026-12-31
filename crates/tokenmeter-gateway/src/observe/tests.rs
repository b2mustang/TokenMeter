//! Responses shaped like the documented examples, with synthetic text and counts.
use super::*;
use serde_json::{Value, json};

const JSON: &str = "application/json; charset=utf-8";
const NDJSON: &str = "application/x-ndjson";
const SSE: &str = "text/event-stream";

/// Read a body whole and one byte at a time. Chunk boundaries must not matter.
fn read(provider: Provider, path: &str, media: &str, body: &str, end: End) -> Option<Reading> {
    let run = |size: usize| {
        let mut observer = Observer::new(provider, Protocol::for_path(provider, path).unwrap());
        observer.begin(Some(media), false);
        body.as_bytes().chunks(size).for_each(|c| observer.push(c));
        observer.finish(end)
    };
    let whole = run(body.len().max(1));
    assert_eq!(format!("{whole:?}"), format!("{:?}", run(1)));
    whole
}

fn events(values: &[Value]) -> String {
    values
        .iter()
        .map(|v| {
            let kind = v["type"].as_str().unwrap_or("message");
            format!("event: {kind}\r\ndata: {v}\r\n\r\n")
        })
        .collect()
}

fn lines(values: &[Value]) -> String {
    values.iter().map(|v| format!("{v}\n")).collect()
}

fn counts(r: &Reading) -> (Option<i64>, Option<i64>) {
    (r.reported.input, r.reported.output)
}

fn ollama_final() -> Value {
    json!({"model":"synthetic:7b-q4_K_M","created_at":"2026-01-01T00:00:00Z","done":true,
        "message":{"role":"assistant","content":""},"done_reason":"stop",
        "total_duration":900,"load_duration":100,"prompt_eval_count":11,
        "prompt_eval_cached_count":8,"prompt_eval_duration":200,"eval_count":18,"eval_duration":600})
}

#[test]
fn ollama_counters_match_in_one_object_and_in_the_final_streamed_line() {
    let part =
        json!({"model":"synthetic:7b-q4_K_M","message":{"content":"synthetic"},"done":false});
    let stream = lines(&[part.clone(), part, ollama_final()]);
    for (media, body) in [
        (JSON, ollama_final().to_string()),
        (NDJSON, stream.clone()),
        // A final line without its newline is complete once the body ends.
        (NDJSON, stream.trim_end().to_owned()),
    ] {
        for path in ["/api/chat", "/api/generate"] {
            let r = read(Provider::Ollama, path, media, &body, End::Eof).unwrap();
            assert_eq!(counts(&r), (Some(11), Some(18)));
            assert_eq!(r.reported.cache_read, Some(8));
            assert_eq!(r.outcome, Outcome::Complete);
            assert_eq!(r.durations.output_eval_duration_ns, Some(600));
            assert_eq!(r.durations.total_duration_ns, Some(900));
            let model = r.model.unwrap();
            assert_eq!(model.name.as_str(), "synthetic");
            assert_eq!(model.revision.unwrap().as_str(), "7b-q4_K_M");
        }
    }
}

#[test]
fn missing_final_counters_stay_unknown_and_reported_zeros_stay_zero() {
    let mut last = ollama_final();
    last.as_object_mut().unwrap().remove("prompt_eval_count");
    last.as_object_mut()
        .unwrap()
        .remove("prompt_eval_cached_count");
    last["eval_count"] = json!(0);
    let r = read(
        Provider::Ollama,
        "/api/chat",
        NDJSON,
        &lines(&[last]),
        End::Eof,
    )
    .unwrap();
    assert_eq!(
        (counts(&r), r.outcome),
        ((None, Some(0)), Outcome::Complete)
    );
}

#[test]
fn unfinished_ollama_streams_are_partial_canceled_or_failed_without_counters() {
    let part = json!({"model":"synthetic","done":false,"eval_count":5});
    let failure = json!({"error":"an error was encountered while running the model"});
    for (values, end, outcome) in [
        (vec![part.clone()], End::Eof, Outcome::Partial),
        (vec![part.clone()], End::Dropped, Outcome::Canceled),
        (vec![part.clone()], End::Error, Outcome::Failed),
        (vec![part, failure], End::Eof, Outcome::Failed),
        (vec![], End::Dropped, Outcome::Canceled),
        // The final message arrived, so a later disconnect changes nothing.
        (vec![ollama_final()], End::Dropped, Outcome::Complete),
    ] {
        let r = read(Provider::Ollama, "/api/chat", NDJSON, &lines(&values), end).unwrap();
        assert_eq!(r.outcome, outcome);
        assert_eq!(r.reported.output.is_some(), outcome == Outcome::Complete);
    }
}

#[test]
fn loading_and_unloading_an_ollama_model_is_not_a_request() {
    for reason in ["load", "unload"] {
        let body = json!({"model":"synthetic","done":true,"done_reason":reason}).to_string();
        assert!(read(Provider::Ollama, "/api/generate", JSON, &body, End::Eof).is_none());
    }
}

#[test]
fn completions_report_usage_when_the_runtime_sends_it() {
    let usage = json!({"prompt_tokens":100,"completion_tokens":30,"total_tokens":130,
        "prompt_tokens_details":{"cached_tokens":20},"completion_tokens_details":{"reasoning_tokens":10}});
    let document = json!({"id":"chatcmpl-1","model":"publisher/synthetic-1","usage":usage,
        "choices":[{"message":{"content":"synthetic"},"finish_reason":"stop"}]});
    let part =
        json!({"model":"publisher/synthetic-1","choices":[{"delta":{"content":"x"}}],"usage":null});
    let last = json!({"model":"publisher/synthetic-1","choices":[],"usage":usage});
    let done = "data: [DONE]\n\n";
    let with_usage = format!("{}{done}", events(&[part.clone(), last.clone()]));
    for provider in [Provider::Ollama, Provider::LmStudio] {
        for path in ["/v1/chat/completions", "/v1/completions"] {
            for (media, body) in [(JSON, document.to_string()), (SSE, with_usage.clone())] {
                let r = read(provider, path, media, &body, End::Eof).unwrap();
                assert_eq!(counts(&r), (Some(100), Some(30)));
                assert_eq!(r.reported.reasoning, Some(10));
                assert_eq!(r.reported.cache_read, Some(20));
                assert_eq!(r.reported.total, Some(130));
                assert_eq!(r.outcome, Outcome::Complete);
                assert_eq!(r.model.unwrap().name.as_str(), "publisher/synthetic-1");
            }
        }
    }
    let path = "/v1/chat/completions";
    let without = format!("{}{done}", events(std::slice::from_ref(&part)));
    let r = read(Provider::LmStudio, path, SSE, &without, End::Eof).unwrap();
    assert_eq!((counts(&r), r.outcome), ((None, None), Outcome::Complete));
    // Running usage in a stream that never finished is not a final count.
    let cut = events(&[part, last]);
    let r = read(Provider::LmStudio, path, SSE, &cut, End::Dropped).unwrap();
    assert_eq!((counts(&r), r.outcome), ((None, None), Outcome::Canceled));
}

#[test]
fn lm_studio_native_stats_match_with_and_without_streaming() {
    let result = json!({"model_instance_id":"publisher/synthetic-1","output":[{"type":"message","content":"synthetic"}],
        "stats":{"input_tokens":646,"total_output_tokens":586,"reasoning_output_tokens":40,
        "tokens_per_second":29.5,"time_to_first_token_seconds":1.088},"response_id":"resp_synthetic"});
    let start = json!({"type":"chat.start","model_instance_id":"publisher/synthetic-1"});
    let delta = json!({"type":"message.delta","content":"synthetic"});
    let error = json!({"type":"error","error":{"type":"unknown","message":"synthetic"}});
    let end = json!({"type":"chat.end","result":result});
    let path = "/api/v1/chat";
    for (media, body, outcome) in [
        (JSON, result.to_string(), Outcome::Complete),
        (
            SSE,
            events(&[start.clone(), delta.clone(), end.clone()]),
            Outcome::Complete,
        ),
        // The documented final payload still follows an error.
        (SSE, events(&[start.clone(), error, end]), Outcome::Failed),
    ] {
        let r = read(Provider::LmStudio, path, media, &body, End::Eof).unwrap();
        assert_eq!((counts(&r), r.outcome), ((Some(646), Some(586)), outcome));
        assert_eq!(r.reported.reasoning, Some(40));
        assert_eq!(r.model.unwrap().name.as_str(), "publisher/synthetic-1");
    }
    let cut = events(&[start, delta]);
    let r = read(Provider::LmStudio, path, SSE, &cut, End::Dropped).unwrap();
    assert_eq!((counts(&r), r.outcome), ((None, None), Outcome::Canceled));
    assert!(r.model.is_some());
}

#[test]
fn responses_use_only_the_final_response_object() {
    let object = |status: &str, usage: Value| json!({"id":"resp_1","model":"synthetic-1","status":status,"usage":usage});
    let usage = json!({"input_tokens":100,"output_tokens":30,"total_tokens":130,
        "input_tokens_details":{"cached_tokens":20},"output_tokens_details":{"reasoning_tokens":10}});
    let created = json!({"type":"response.created","response":object("in_progress", json!({"input_tokens":1}))});
    let path = "/v1/responses";
    for (kind, status, outcome) in [
        ("response.completed", "completed", Outcome::Complete),
        ("response.incomplete", "incomplete", Outcome::Complete),
        ("response.failed", "failed", Outcome::Failed),
    ] {
        let last = json!({"type":kind,"response":object(status, usage.clone())});
        let body = events(&[created.clone(), last]);
        let r = read(Provider::LmStudio, path, SSE, &body, End::Eof).unwrap();
        assert_eq!((counts(&r), r.outcome), ((Some(100), Some(30)), outcome));
        assert_eq!(r.reported.reasoning, Some(10));
    }
    let body = object("completed", usage).to_string();
    let r = read(Provider::Ollama, path, JSON, &body, End::Eof).unwrap();
    assert_eq!(counts(&r), (Some(100), Some(30)));
    let body = events(&[created]);
    let r = read(Provider::Ollama, path, SSE, &body, End::Eof).unwrap();
    assert_eq!((counts(&r), r.outcome), ((None, None), Outcome::Partial));
}

#[test]
fn messages_ignore_provisional_counts_and_uncertain_cached_input() {
    let start = |input: i64| {
        json!({"type":"message_start","message":{"model":"synthetic-1",
        "usage":{"input_tokens":input,"output_tokens":1}}})
    };
    let delta = |usage: Value| json!({"type":"message_delta","delta":{},"usage":usage});
    let stop = json!({"type":"message_stop"});
    let path = "/v1/messages";
    for (first, last, expected) in [
        (100, json!({"output_tokens":30}), (Some(100), Some(30))),
        (
            90,
            json!({"input_tokens":100,"output_tokens":30}),
            (Some(100), Some(30)),
        ),
        (0, json!({"output_tokens":30}), (None, Some(30))),
        (
            100,
            json!({"input_tokens":100,"output_tokens":30,"cache_read_input_tokens":5}),
            (None, Some(30)),
        ),
    ] {
        let body = events(&[start(first), delta(last), stop.clone()]);
        let r = read(Provider::Ollama, path, SSE, &body, End::Eof).unwrap();
        assert_eq!((counts(&r), r.outcome), (expected, Outcome::Complete));
    }
    let r = read(
        Provider::Ollama,
        path,
        SSE,
        &events(&[start(100)]),
        End::Dropped,
    )
    .unwrap();
    assert_eq!((counts(&r), r.outcome), ((None, None), Outcome::Canceled));
    let body = json!({"type":"message","model":"synthetic-1","content":[],
        "usage":{"input_tokens":100,"output_tokens":30}})
    .to_string();
    let r = read(Provider::LmStudio, path, JSON, &body, End::Eof).unwrap();
    assert_eq!(counts(&r), (Some(100), Some(30)));
}

#[test]
fn invalid_counters_become_unknown() {
    for usage in [
        json!({"prompt_tokens":-1,"completion_tokens":30}),
        json!({"prompt_tokens":100,"completion_tokens":30,"completion_tokens_details":{"reasoning_tokens":31}}),
        json!({"prompt_tokens":i64::MAX,"completion_tokens":30}),
    ] {
        let body = json!({"model":"synthetic-1","usage":usage}).to_string();
        let path = "/v1/chat/completions";
        let r = read(Provider::LmStudio, path, JSON, &body, End::Eof).unwrap();
        assert_eq!((counts(&r), r.outcome), ((None, None), Outcome::Complete));
    }
    let body = json!({"usage":{"prompt_tokens":1.5}}).to_string();
    let path = "/v1/completions";
    let r = read(Provider::LmStudio, path, JSON, &body, End::Eof).unwrap();
    assert_eq!((counts(&r), r.outcome), ((None, None), Outcome::Partial));
}

#[test]
fn oversized_compressed_and_unknown_bodies_are_not_buffered() {
    let new = || Observer::new(Provider::Ollama, Protocol::Ollama);
    let long = vec![b'x'; MAX_MESSAGE_BYTES / 2 + 1];
    let mut observer = new();
    observer.begin(Some(NDJSON), false);
    observer.push(&long);
    observer.push(&long);
    assert_eq!(observer.buffer.capacity(), 0);
    // The stream recovers after the oversized line.
    observer.push(b"\n");
    observer.push(lines(&[ollama_final()]).as_bytes());
    assert_eq!(
        counts(&observer.finish(End::Eof).unwrap()),
        (Some(11), Some(18))
    );

    let mut events = Observer::new(Provider::LmStudio, Protocol::Completions);
    events.begin(Some(SSE), false);
    for _ in 0..3 {
        events.push(b"data: ");
        events.push(&long);
        events.push(b"\n");
    }
    assert!(events.event.is_empty());
    events.push(b"\ndata: [DONE]\n\n");
    assert!(events.finished);

    for (media, encoded) in [
        (Some(JSON), true),
        (Some("text/html"), false),
        (None, false),
    ] {
        let mut observer = new();
        observer.begin(media, encoded);
        observer.push(ollama_final().to_string().as_bytes());
        assert!(observer.buffer.is_empty());
        let r = observer.finish(End::Eof).unwrap();
        assert_eq!((counts(&r), r.outcome), ((None, None), Outcome::Partial));
    }
}

#[test]
fn model_names_exclude_anything_that_is_not_a_plain_name() {
    let parse = |provider, value| {
        ModelName::parse(provider, value).map(|m| {
            (
                m.name.as_str().to_owned(),
                m.revision.map(|r| r.as_str().to_owned()),
            )
        })
    };
    let some = |name: &str, tag: Option<&str>| Some((name.to_owned(), tag.map(str::to_owned)));
    use Provider::{LmStudio, Ollama};
    assert_eq!(
        parse(Ollama, "synthetic"),
        some("synthetic", Some("latest"))
    );
    assert_eq!(
        parse(Ollama, "host.example/pub/synthetic:7b"),
        some("host.example/pub/synthetic", Some("7b"))
    );
    assert_eq!(
        parse(LmStudio, "pub/synthetic"),
        some("pub/synthetic", None)
    );
    for value in [
        "",
        "/home/user/model",
        "C:\\Users\\model",
        "../model",
        "a/../b",
        "a/b/c/d",
        "two words",
        "name:",
    ] {
        assert_eq!(parse(Ollama, value), None, "{value}");
        assert_eq!(parse(LmStudio, value), None, "{value}");
    }
}

#[test]
fn only_exact_inference_paths_are_read() {
    for path in [
        "/api/tags",
        "/api/embed",
        "/v1/embeddings",
        "/api/chat/",
        "//api/chat",
    ] {
        assert_eq!(Protocol::for_path(Provider::Ollama, path), None);
    }
    assert_eq!(Protocol::for_path(Provider::LmStudio, "/api/chat"), None);
    assert_eq!(Protocol::for_path(Provider::Ollama, "/api/v1/chat"), None);
}
