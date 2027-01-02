//! Host tests of the emitter's own contract. These do not execute guest code;
//! guest behaviour is covered by tests/parity.mjs.

const SCALAR: &str = "fnc add(int a, int b): int { return a + b; }\n\
                      pub fnc main(): int { stdio.println(add(1, 2)); return 0; }";

#[test]
fn output_is_deterministic() {
    let a = atto_c::compile_to_c(SCALAR).unwrap();
    let b = atto_c::compile_to_c(SCALAR).unwrap();
    assert_eq!(a, b);
}

#[test]
fn output_uses_only_the_runtime_header_and_checked_math() {
    let c = atto_c::compile_to_c(SCALAR).unwrap();
    let includes: Vec<&str> = c.lines().filter(|l| l.starts_with("#include")).collect();
    assert_eq!(includes, ["#include \"atto_rt.h\""]);
    assert!(c.contains("atto_add64(v0, v1)"), "signed + must go through the checked helper:\n{c}");
    assert!(!c.contains("({"), "no GNU statement expressions:\n{c}");
    assert!(!c.contains("__builtin"), "builtins live only in atto_rt.h:\n{c}");
}

#[test]
fn doubles_add_one_header_and_exact_constants() {
    let c = atto_c::compile_to_c("pub fnc main(): int { stdio.println(0.1 + 1 / 2); return 0; }").unwrap();
    let includes: Vec<&str> = c.lines().filter(|l| l.starts_with("#include")).collect();
    assert_eq!(includes, ["#include \"atto_rt.h\"", "#include \"atto_rt_f64.h\""]);
    assert!(c.contains("0x1.999999999999ap-4"), "literals are exact:\n{c}");
    assert!(!c.contains("atto_div64"), "`/` is not whole-number division:\n{c}");
    // No value is a double here, only the operands of the comparison.
    let c = atto_c::compile_to_c("pub fnc main(): int { if (1.5 < 2.5) { return 1; } return 0; }").unwrap();
    assert!(c.contains("atto_rt_f64.h"), "{c}");
}

#[test]
fn strings_add_one_header_and_count_program_data() {
    let c = atto_c::compile_to_c("pub fnc main(): int { let string s = \"abc\"; stdio.println(s + \"de\"); return 0; }").unwrap();
    let includes: Vec<&str> = c.lines().filter(|l| l.starts_with("#include")).collect();
    assert_eq!(includes, ["#include \"atto_rt.h\"", "#include \"atto_rt_str.h\""]);
    assert!(c.contains("atto_heap_init(5);"), "{c}");
    // Printing a literal needs no string values.
    let c = atto_c::compile_to_c("pub fnc main(): int { stdio.println(\"abc\"); return 0; }").unwrap();
    assert!(!c.contains("atto_rt_str.h") && !c.contains("atto_heap_init"), "{c}");
}

#[test]
fn objects_add_one_header_and_only_reachable_functions() {
    let class = "define class Box as pub let int n = 20; pub mtd unused(): int { return 1; } end\n";
    let c = atto_c::compile_to_c(&format!("{class}pub fnc main(): int {{ val b = new Box(); return b.n; }}")).unwrap();
    let includes: Vec<&str> = c.lines().filter(|l| l.starts_with("#include")).collect();
    assert_eq!(includes, ["#include \"atto_rt.h\"", "#include \"atto_rt_obj.h\""]);
    assert!(c.contains("atto_object(1)") && c.contains("atto_heap_init("), "{c}");
    assert!(!c.contains("copy_shallow") && !c.contains("unused"), "{c}");
    // A class that is never used costs nothing.
    let c = atto_c::compile_to_c(&format!("{class}pub fnc main(): int {{ return 0; }}")).unwrap();
    assert!(!c.contains("atto_rt_obj.h") && !c.contains("atto_heap_init"), "{c}");
}

#[test]
fn plain_enums_need_no_header_and_options_take_memory_first() {
    let c = atto_c::compile_to_c("define enum Color as\nRed\nGreen\nend\npub fnc main(): int { val c = Color.Green; return c == Color.Red ? 1 : 0; }").unwrap();
    assert!(!c.contains("atto_rt_obj.h") && !c.contains("atto_heap_init"), "{c}");
    let c = atto_c::compile_to_c("fnc n(): int { return 1; }\npub fnc main(): int { let Option<int> x = Some(n()); return 0; }").unwrap();
    let main = &c[c.rfind("_main(void) {").unwrap() - 200..];
    let (memory, payload) = (main.find("atto_object(2)").unwrap(), main.find("_n()").unwrap());
    assert!(c.contains("atto_rt_obj.h") && memory < payload, "{c}");
}

#[test]
fn only_functions_that_recurse_or_throw_pay_for_it() {
    let c = atto_c::compile_to_c(
        "fnc plain(int n): int { return n; }\n\
         fnc down(int n): int { if n == 0 { return plain(0); } return down(n - 1); }\n\
         fnc risky(int n): int { if n > 1 { throw Error(\"no\"); } return n; }\n\
         pub fnc main(): int { let Option<int> o = trap risky(2); return down(3); }",
    )
    .unwrap();
    let signature = |name: &str| c.lines().find(|l| l.contains(&format!("_{name}(")) && l.ends_with(';')).unwrap().to_string();
    assert!(signature("plain").ends_with("_plain(int64_t v0);"), "{c}");
    assert!(signature("down").ends_with("_down(uint32_t depth, int64_t v0);"), "{c}");
    assert!(signature("risky").ends_with("_risky(atto_error *err, int64_t v0);"), "{c}");
    // main traps the only error, so nothing can leave it.
    assert!(signature("main").ends_with("_main(uint32_t depth);") && !c.contains("atto_uncaught"), "{c}");
}

#[test]
fn a_recursive_library_export_keeps_its_signature() {
    let unit = "pub fnc sum(int n): int { if n == 0 { return 0; } return n + sum(n - 1); }";
    let c = atto_c::compile_library(unit, "core/sum", "sum.atto.h").unwrap();
    assert!(c.contains("int64_t atto_core_sum_sum(int64_t v0) {\n    return atto_fn0_sum(0, v0);"), "{c}");
}

#[test]
fn a_double_never_becomes_an_int() {
    let err = atto_c::compile_to_c("pub fnc main(): int { val int n = 4 / 2; return n; }").unwrap_err();
    assert_eq!(err.code, "E_TYPE", "{err}");
}

#[test]
fn unsupported_constructs_fail_closed() {
    for src in [
        "define actor A as\n receive(ActorMail<int> mail): void { return; }\nend\npub fnc one(): int { val a = spawn A(); return 1; }",
    ] {
        let err = atto_c::compile_library(src, "test/unit", "unit.atto.h").expect_err(src);
        assert_eq!(err.code, "E_C_UNSUPPORTED", "{src}: {err}");
    }
}

const COUNTER: &str = "define actor Counter as
    state { let int total = 0; }
    receive(ActorMail<int> mail): void {
        self.handle_state(critical-write |s| -> { s.total = s.total + mail.value; });
        return;
    }
end
";

#[test]
fn actors_add_one_header_and_a_memory_area_only_for_turns_that_need_it() {
    let c = atto_c::compile_to_c(&format!("{COUNTER}pub fnc main(): int {{ val a = spawn Counter(); a.send(1); return 0; }}")).unwrap();
    let includes: Vec<&str> = c.lines().filter(|l| l.starts_with("#include")).collect();
    assert_eq!(includes, ["#include \"atto_rt.h\"", "#include \"atto_rt_actor.h\""]);
    assert!(!c.contains("atto_turn_area"), "{c}");
    let joins = COUNTER.replace("return;", "stdio.println(\"a\" + \"b\"); return;");
    let c = atto_c::compile_to_c(&format!("{joins}pub fnc main(): int {{ val a = spawn Counter(); a.send(1); return 0; }}")).unwrap();
    assert!(c.contains("static atto_slot atto_turn_area[ATTO_HEAP_BYTES / 8];"), "{c}");
    // Only main joins strings: turns need no area.
    let c = atto_c::compile_to_c(&format!("{COUNTER}pub fnc main(): int {{ val a = spawn Counter(); a.send(1); stdio.println(\"a\" + \"b\"); return 0; }}")).unwrap();
    assert!(!c.contains("atto_turn_area"), "{c}");
}

#[test]
fn a_turn_changes_the_state_only_when_it_succeeds() {
    let c = atto_c::compile_to_c(&format!("{COUNTER}pub fnc main(): int {{ val a = spawn Counter(); a.send(1); return 0; }}")).unwrap();
    let turn = c.split("static void atto_turn(void) {").nth(1).and_then(|t| t.split("\n}\n").next()).expect(&c);
    let at = |text: &str| turn.find(text).unwrap_or_else(|| panic!("{text} not in {turn}"));
    assert!(at("atto_work[i] = state[i]") < at("atto_attempt(atto_receive)"), "{turn}");
    assert!(at("atto_attempt(atto_receive)") < at("if (panic)") && at("if (panic)") < at("state[i] = atto_work[i]"), "{turn}");
    // Only the runtime may jump.
    assert!(!c.contains("setjmp") && !c.contains("longjmp"), "{c}");
}

#[test]
fn a_failed_turn_gives_back_what_it_sent_and_started() {
    let c = atto_c::compile_to_c("define actor Child as
  receive(ActorMail<int> mail): void { stdio.println(mail.value); return; }
end
define actor Parent as
  receive(ActorMail<int> mail): void { val c = spawn Child(); c.send(mail.value); return; }
end
pub fnc main(): int { val p = spawn Parent(); p.send(1); return 0; }").unwrap();
    let body = |name: &str| c.split(&format!("static void {name}")).nth(1).and_then(|t| t.split("\n}\n").next()).expect(&c);
    let turn = body("atto_turn(void) {");
    let at = |text: &str| turn.find(text).unwrap_or_else(|| panic!("{text} not in {turn}"));
    assert!(at("waiting = atto_queue_len, started = atto_actor_count") < at("atto_attempt(atto_receive)"), "{turn}");
    assert!(at("if (panic)") < at("atto_mail_cut(waiting)") && at("if (panic)") < at("atto_actor_count = started"), "{turn}");
    // No turn starts inside a turn.
    let send = body("atto_send(uint32_t to, int64_t value) {");
    let (inside, outside) = send.split_once("} else {").expect(send);
    assert!(inside.contains("if (atto_in_turn)") && !inside.contains("atto_turn()") && outside.contains("atto_turn()"), "{send}");
}

/// An actor with two starting values, and a main that gives them out of order.
const STARTED: &str = "define actor Worker as
  init { int seed; int step; }
  state { let int count; }
  on_start(): void {
    const data = self.take_init();
    self.handle_state(critical-write |s| -> { s.count = data.seed + data.step; });
    return;
  }
  receive(ActorMail<int> mail): void { stdio.println(self.handle_state(critical-read |s| -> s.count)); return; }
end
pub fnc main(): int { val w = spawn Worker() with { init { step = 2; seed = 40; } }; SEND return 0; }";

#[test]
fn starting_values_are_given_in_the_order_of_init() {
    let c = atto_c::compile_to_c(&STARTED.replace("SEND", "w.send(1);")).unwrap();
    assert!(c.contains(", 2, (const int64_t[]){INT64_C(40), INT64_C(2)})"), "{c}");
    assert!(c.contains("static int64_t atto_init[ATTO_MAX_ACTORS][2];"), "{c}");
}

#[test]
fn every_actor_starts_before_the_next_message_and_before_the_end() {
    let c = atto_c::compile_to_c(&STARTED.replace("SEND", "w.send(1);")).unwrap();
    let body = |name: &str| c.split(name).nth(1).and_then(|t| t.split("\n}\n").next()).expect(&c);
    let turn = body("static void atto_turn(void) {");
    assert!(turn.find("atto_start_actors();").unwrap() < turn.find("atto_mail_take()").unwrap(), "{turn}");
    let main = body("int64_t atto_guest_main(void) {");
    let at = |text: &str| main.find(text).unwrap_or_else(|| panic!("{text} not in {main}"));
    assert!(at("atto_turn()") < at("atto_start_actors()") && at("atto_start_actors()") < at("atto_actors_finish()"), "{main}");
    // Without mail there are no turns, but actors still start.
    let c = atto_c::compile_to_c(&STARTED.replace("SEND", "")).unwrap();
    assert!(!c.contains("atto_turn(") && c.contains("    atto_start_actors();\n    return"), "{c}");
}

#[test]
fn actors_without_on_start_are_emitted_as_before() {
    let c = atto_c::compile_to_c(&format!("{COUNTER}pub fnc main(): int {{ val a = spawn Counter(); a.send(1); return 0; }}")).unwrap();
    assert!(c.contains("atto_spawn(uint32_t type) {") && !c.contains("atto_init") && !c.contains("atto_start_actors"), "{c}");
}

#[test]
fn only_a_program_that_reads_the_answer_of_a_send_asks_for_one() {
    let with = |body: &str| atto_c::compile_to_c(&format!("{COUNTER}pub fnc main(): int {{ val a = spawn Counter(); {body} return 0; }}")).unwrap();
    let ignores = with("a.send(1);");
    assert!(ignores.contains("atto_send(uint32_t to") && !ignores.contains("atto_send_result"), "{ignores}");
    let reads = with("if a.send(1).is_err() then return 1; fi");
    assert!(reads.contains("atto_send_result(uint32_t to") && !reads.contains("atto_send(uint32_t to"), "{reads}");
    // `main` never gets FULL, and a refusal must come before the message is queued.
    let send = reads.split("atto_send_result(uint32_t to, int64_t value) {").nth(1).and_then(|t| t.split("\n}\n").next()).expect(&reads);
    let at = |text: &str| send.find(text).unwrap_or_else(|| panic!("{text} not in {send}"));
    assert!(at("atto_turn()") < at("ATTO_SEND_TERMINATED") && at("ATTO_SEND_TERMINATED") < at("ATTO_SEND_FULL") && at("ATTO_SEND_FULL") < at("atto_mail_put"), "{send}");
}

#[test]
fn an_actor_that_only_an_actor_could_start_costs_nothing() {
    let c = atto_c::compile_to_c(&format!("{COUNTER}define actor Parent as
  receive(ActorMail<int> mail): void {{ val c = spawn Counter(); c.send(1); return; }}
end
pub fnc main(): int {{ val p = spawn Parent(); return 0; }}")).unwrap();
    // `main` never sends, so Parent never runs and Counter never starts.
    assert!(c.contains("atto_rt_actor.h") && !c.contains("Counter") && !c.contains("atto_turn"), "{c}");
}

#[test]
fn an_actor_that_is_never_started_costs_nothing() {
    let c = atto_c::compile_to_c(&format!("{COUNTER}pub fnc main(): int {{ return 0; }}")).unwrap();
    assert!(!c.contains("atto_rt_actor.h") && !c.contains("Counter"), "{c}");
}

#[test]
fn actor_fields_are_reached_only_through_handle_state() {
    let direct = COUNTER.replace("self.handle_state(critical-write |s| -> { s.total = s.total + mail.value; });", "self.total = mail.value;");
    let err = atto_c::compile_to_c(&format!("{direct}pub fnc main(): int {{ return 0; }}")).unwrap_err();
    assert_eq!(err.code, "E_SEALED", "{err}");
}

#[test]
fn frontend_errors_pass_through_unchanged() {
    let err = atto_c::compile_to_c("pub fnc main(): int { return }").unwrap_err();
    assert_ne!(err.code, "E_C_UNSUPPORTED");
}

#[test]
fn reserved_words_never_name_a_module() {
    for name in ["class", "class.foo", "foo.class", "ifnot", "foo.unless"] {
        let source = format!("define module {name} {{ pub fnc one(): int {{ return 1; }} }}\npub fnc main(): int {{ return 1; }}");
        let err = atto_c::compile_to_c(&source).expect_err(name);
        assert!(format!("{err:?}").contains("E_RESERVED"), "{name}: {err:?}");
    }
}

#[test]
fn sync_is_not_reserved_and_can_name_a_module() {
    for name in ["sync", "foo.sync"] {
        let source = format!("define module {name} {{ pub fnc one(): int {{ return 42; }} }}\npub fnc main(): int {{ return {name}.one(); }}");
        atto_c::compile_to_c(&source).unwrap_or_else(|err| panic!("{name}: {err}"));
    }
}

#[test]
fn module_rules_come_from_the_shared_frontend() {
    let module = "define module foo.bar { fnc hidden(): int { return 1; } pub fnc one(): int { return 1; } }\n";
    for (main, code) in [
        ("return foo.bar.hidden();", "E_PRIVATE"),
        ("let foo = 1; return foo.bar.one() + foo;", "E_MODULE_PATH_AMBIGUOUS"),
    ] {
        let err = atto_c::compile_to_c(&format!("{module}pub fnc main(): int {{ {main} }}")).expect_err(main);
        assert_eq!(err.code, code, "{main}: {err}");
    }
}
