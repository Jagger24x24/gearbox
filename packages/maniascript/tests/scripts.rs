//! Runs small scripts, for the rules of the language that the game's menus count on.

use std::cell::RefCell;
use std::rc::Rc;

use anyhow::{Result, bail};
use gearbox_maniascript::{Attached, Host, Library, Machine, Object, Progress, Symbol, Value};

/// A game with nothing in it but objects.
struct Bare(Vec<String>);

impl Host for Bare {
    fn get(&mut self, _: Object, name: Symbol) -> Result<Value> {
        bail!("nothing has {name}")
    }
    fn set(&mut self, _: Object, name: Symbol, _: Value) -> Result<()> {
        bail!("nothing has {name}")
    }
    fn call(&mut self, _: Object, name: Symbol, _: &[Value]) -> Result<Value> {
        bail!("nothing does {name}")
    }
    fn is(&self, object: Object, class: Symbol) -> bool {
        object.class == class
    }
    fn log(&mut self, message: &str) {
        self.0.push(message.into());
    }
    fn clock_offset(&self) -> i64 {
        0
    }
}

fn object(id: u32) -> Object {
    Object { class: Symbol::new("CThing"), id }
}

/// Call the function `Try` of a script.
fn call(script: &str, arguments: Vec<Value>) -> Value {
    let library = Library::default();
    let module = library.read("test", script, &|path| bail!("no script {path}")).unwrap();
    let mut machine = Machine::new(&module, object(1), Rc::new(RefCell::new(Attached::default()))).unwrap();
    machine.call(&mut Bare(Vec::new()), &module, "Try", arguments).unwrap()
}

#[test]
fn another_object_takes_the_place_of_the_one_in_a_map() {
    let script = r#"
        #Struct K_State { CThing[Text] Focus; }
        CThing Try(CThing _First, CThing _Second) {
            declare K_State State = K_State { Focus = ["group" => _First] };
            State.Focus["group"] = _Second;
            return State.Focus["group"];
        }"#;
    let found = call(script, vec![Value::Object(object(2)), Value::Object(object(3))]);
    assert_eq!(found, Value::Object(object(3)));
}

#[test]
fn copies_of_lists_and_structures_are_their_own() {
    let script = r#"
        #Struct K_Pair { Integer[] Numbers; }
        Text Try() {
            declare K_Pair First = K_Pair { Numbers = [1, 2] };
            declare K_Pair Second = First;
            Second.Numbers.add(3);
            Second.Numbers[0] = 9;
            return First.Numbers.count ^ " " ^ First.Numbers[0] ^ " " ^ Second.Numbers.count;
        }"#;
    assert_eq!(&*call(script, Vec::new()).text(), "2 1 3");
}

#[test]
fn a_choice_is_written_with_its_kind() {
    let script = r#"Text Try() { return "" ^ CMlScriptEvent::EMenuNavAction::Up; }"#;
    assert_eq!(&*call(script, Vec::new()).text(), "::EMenuNavAction::Up");
}

#[test]
fn a_script_goes_on_after_each_pause() {
    let script = r#"main() { log("one"); yield; log("two"); sleep(100); log("three"); }"#;
    let library = Library::default();
    let module = library.read("test", script, &|path| bail!("no script {path}")).unwrap();
    let mut machine = Machine::new(&module, object(1), Rc::new(RefCell::new(Attached::default()))).unwrap();
    let mut host = Bare(Vec::new());
    let mut heard = Vec::new();
    for now in [0, 16, 50, 200] {
        let progress = machine.run(&mut host, now, 1000).unwrap();
        heard.push((progress == Progress::Done, host.0.len()));
    }
    assert_eq!(heard, [(false, 1), (false, 2), (false, 2), (true, 3)]);
}

#[test]
fn a_loop_with_a_step_below_zero_counts_down() {
    let script = r#"
        Text Try() {
            declare Text Seen;
            for (At, 1, 4, -1) Seen ^= At;
            for (At, 0, -1, -1) Seen ^= "never";
            for (At, 0, 4, 2) Seen ^= At;
            return Seen;
        }"#;
    assert_eq!(call(script, Vec::new()), Value::from("4321024"));
}

#[test]
fn a_missing_key_of_a_map_gives_an_empty_value() {
    let script = r#"
        #Struct K_State { Integer[][Integer] Lists; }
        Integer Try() {
            declare K_State State;
            State.Lists[3].add(8);
            return State.Lists[2].count + State.Lists[3].count;
        }"#;
    assert_eq!(call(script, Vec::new()), Value::Integer(1));
}
