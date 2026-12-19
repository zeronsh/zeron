use zeron_plugin_tests::{
    Node, host_checking, host_checks, host_checks_with, plugin, zeron, zgx_src,
};

const THREADS_WASM_HAS_NONE: &str = "it starts a thread: wasm has none";
const ITS_SERVER_ANSWERS_ON_A_THREAD: &str = "its server answers on a thread: wasm has none";
const A_RELATIVE_PATH: &str = "a relative path: zgx reads it from the app's folder, Odin's wasi files from / (odin-lang/Odin#8914)";

const NOT_IN_WASM: &[(&str, &str)] = &[
    (
        "a_threads_buffers_outlive_the_allocator_they_first_grew_in",
        THREADS_WASM_HAS_NONE,
    ),
    (
        "a_server_no_request_reached_stops",
        ITS_SERVER_ANSWERS_ON_A_THREAD,
    ),
    (
        "a_fetch_answers_with_its_status_headers_and_body",
        ITS_SERVER_ANSWERS_ON_A_THREAD,
    ),
    (
        "a_streamed_fetch_is_told_its_text_and_events_as_they_arrive",
        ITS_SERVER_ANSWERS_ON_A_THREAD,
    ),
    (
        "a_cancelled_fetch_closes_its_connection_and_says_so",
        ITS_SERVER_ANSWERS_ON_A_THREAD,
    ),
    (
        "a_fetch_sends_a_form_and_a_file",
        ITS_SERVER_ANSWERS_ON_A_THREAD,
    ),
    ("a_wav_file_is_read_as_it_was_written", A_RELATIVE_PATH),
    ("a_folder_kept_is_found_on_a_later_run", A_RELATIVE_PATH),
];

const EXAMPLES_AND_A_TEXT_EACH_SHOWS: &[(&str, &str)] = &[
    ("counter", "Clicked 0 times"),
    ("composed", "Clicked 0 times"),
    ("messages", "Message 0"),
    ("notes", "Write a note, then Enter"),
    ("tasks", "Tasks"),
];

fn example(name: &str) -> std::path::PathBuf {
    plugin(name, &zeron().join("plugin/tests/examples").join(name), &[])
}

#[test]
fn the_counter_built_for_wasm_is_contributed_into_an_odin_host_and_clicked() {
    let wasm = example("counter");
    assert!(
        host_checks("counter", &wasm, &[]),
        "the counter plugin's checks pass"
    );
}

#[test]
fn every_zgx_example_built_for_wasm_shows_in_an_odin_host() {
    for (name, text) in EXAMPLES_AND_A_TEXT_EACH_SHOWS {
        let wasm = example(name);
        assert!(
            host_checks("shows", &wasm, &[text]),
            "{name} shows {text:?} as a plugin"
        );
    }
}

#[test]
fn a_plugin_with_a_view_and_a_service_starts_neither_on_load_and_each_when_asked() {
    let wasm = plugin("entries", &zeron().join("plugin/tests/entries"), &[]);
    assert!(
        host_checks("entries", &wasm, &[]),
        "the entries plugin's checks pass"
    );
    assert!(
        host_checks("view-only", &example("counter"), &[]),
        "a plugin of guest.ui alone says it has a view only"
    );
}

fn zgx_odin_tests() -> Vec<String> {
    let dir = zgx_src().join("bindings/odin/tests");
    let mut names = Vec::new();
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .expect("zgx's Odin tests")
        .map(|e| e.expect("a test file").path())
        .filter(|p| p.extension().is_some_and(|e| e == "odin"))
        .collect();
    files.sort();
    for file in files {
        let text = std::fs::read_to_string(&file).expect("a test file");
        let mut rest = text.as_str();
        while let Some(at) = rest.find("@(test)") {
            rest = &rest[at + "@(test)".len()..];
            let name: String = rest
                .trim_start()
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            names.push(name);
        }
    }
    names
}

#[test]
fn zgxs_odin_tests_pass_as_one_plugin() {
    let mut names = zgx_odin_tests();
    for (name, _) in NOT_IN_WASM {
        assert!(
            names.iter().any(|n| n == name),
            "{name} is one of zgx's Odin tests"
        );
    }
    names.retain(|n| !NOT_IN_WASM.iter().any(|(skip, _)| skip == n));
    let wasm = plugin(
        "zgx-odin-tests",
        &zeron().join("plugin/tests/suite"),
        &[
            "-build-mode:test".to_string(),
            "-all-packages".to_string(),
            "-define:ODIN_TEST_FANCY=false".to_string(),
            format!("-define:ODIN_TEST_NAMES={}", names.join(",")),
        ],
    );
    assert!(
        host_checks("runs", &wasm, &[]),
        "zgx's Odin tests ran to the end in one plugin and passed ({} of them, {} left out as NOT_IN_WASM says)",
        names.len(),
        NOT_IN_WASM.len()
    );
}

const WHAT_THE_ZSP_PLUGIN_SHOWS: &str =
    "zsp: wrote and read note 1, note 2, note 3; asked 2; called FROM WASM; fetch did not wait";

#[test]
fn a_plugin_writes_reads_asks_and_calls_through_a_zspd_node_over_zgxs_websocket() {
    let node = Node::start("zsp-node");
    let wasm = plugin("zsp", &zeron().join("plugin/tests/zsp"), &[]);
    assert!(
        host_checks_with(
            "reaches",
            &wasm,
            &[WHAT_THE_ZSP_PLUGIN_SHOWS],
            &[
                ("ZERON_ZSP_ADDRESS", &node.address),
                ("ZERON_ZSP_TOKEN", &node.token)
            ],
        ),
        "the zsp plugin, on zsp's client over zgx's WebSocket to the zspd at {}, shows {WHAT_THE_ZSP_PLUGIN_SHOWS:?}",
        node.address
    );
}

#[test]
fn a_zsp_plugin_started_before_its_node_opens_its_websocket_again_until_the_node_answers() {
    let mut node = Node::made("zsp-node-late");
    let wasm = plugin("zsp", &zeron().join("plugin/tests/zsp"), &[]);
    let mut host = host_checking(
        "reaches",
        &wasm,
        &[WHAT_THE_ZSP_PLUGIN_SHOWS],
        &[
            ("ZERON_ZSP_ADDRESS", &node.address),
            ("ZERON_ZSP_TOKEN", &node.token),
        ],
    );
    std::thread::sleep(std::time::Duration::from_millis(1500));
    node.run();
    let ended = host.wait().expect("the plugin host test runs");
    assert!(
        ended.success(),
        "the zsp plugin, its sockets refused for a second and a half, opens one again once the zspd at {} listens, and shows {WHAT_THE_ZSP_PLUGIN_SHOWS:?}",
        node.address
    );
}
