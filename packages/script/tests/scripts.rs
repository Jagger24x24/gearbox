//! Scripts that print what they do, run without a host of their own.

use std::rc::Rc;

use anyhow::{Result, bail};
use gearbox_script::{Call, Enumeration, Host, Machine, Native, Type, Value, compile};

struct Printer(Vec<String>);

impl Host for Printer {
    fn call(&mut self, _: &mut Machine, name: &str, call: &mut Call) -> Result<Option<Value>> {
        match name {
            "print" => {
                self.0.push(call.get(0)?.text());
                Ok(Some(Value::Void))
            }
            _ => Ok(None),
        }
    }
    fn value(&mut self, _: &str) -> Option<Value> {
        None
    }
    fn field(&mut self, _: &Rc<Native>, name: &str) -> Result<Value> {
        bail!("no {name}")
    }
    fn set_field(&mut self, _: &mut Machine, _: &Rc<Native>, name: &str, _: Value) -> Result<()> {
        bail!("no {name}")
    }
    fn method(&mut self, _: &mut Machine, _: &Rc<Native>, _: &str, _: &mut Call) -> Result<Option<Value>> {
        Ok(None)
    }
    fn index(&mut self, _: &Rc<Native>, _: &[Value]) -> Result<Value> {
        bail!("no index")
    }
    fn set_index(&mut self, _: &Rc<Native>, _: &[Value], _: Value) -> Result<()> {
        bail!("no index")
    }
    fn default(&mut self, _: &str) -> Option<Value> {
        None
    }
    fn construct(&mut self, _: &str, _: &mut Call) -> Result<Option<Value>> {
        Ok(None)
    }
    fn enumeration(&mut self, _: &str) -> Option<Rc<Enumeration>> {
        None
    }
    fn is_a(&self, object: &Native, kind: &str) -> bool {
        *object.class == *kind
    }
    fn convert(&mut self, _: &Rc<Native>, _: &Type) -> Option<Value> {
        None
    }
}

/// What a script prints within a few frames, and the errors of its coroutines.
fn printed(source: &str) -> Vec<String> {
    let program = compile(&[("test.as".into(), source.into())]).unwrap();
    let main = program.function("Main").unwrap();
    let (mut machine, mut host) = (Machine::new(program), Printer(Vec::new()));
    machine.initialize(&mut host).unwrap();
    machine.start(&mut host, main).unwrap();
    for _ in 0..6 {
        for error in machine.advance(&mut host) {
            host.0.push(format!("error: {error:#}"));
        }
    }
    host.0
}

#[test]
fn classes_inherit_and_override() {
    let source = r#"
        class Base {
            int size = 2;
            Base() { print("base"); }
            string Name() { return "base"; }
            int get_Double() { return size * 2; }
            void set_Double(int value) { size = value / 2; }
            string Describe() { return Name() + " " + size; }
        }
        class Child : Base {
            array<int> list = {1, 2};
            Child(int size) { super(); this.size = size; }
            string Name() override { return "child of " + Base::Name(); }
        }
        void Main() {
            Base@ object = Child(5);
            print(object.Describe());
            object.Double = 20;
            print("" + object.Double + " " + object.size);
            Child@ child = cast<Child>(object);
            print("" + (child !is null) + child.list.Length);
        }
    "#;
    assert_eq!(printed(source), ["base", "child of base 5", "20 10", "true2"]);
}

#[test]
fn values_are_copied_and_handles_are_not() {
    let source = r#"
        class Point { vec2 place; int[] list; }
        void Change(Point@ point) { point.place.x += 3; point.list.InsertLast(1); }
        void Main() {
            Point a;
            Point b = a;
            Point@ c = a;
            Change(a);
            print("" + a.place.x + b.place.x + c.place.x + a.list.Length + b.list.Length);
            int[] first = {3, 1, 2};
            int[] second = first;
            second[0] = 9;
            first.SortAsc();
            print("" + first[0] + first[2] + second[0]);
            uint8 small = 255; small++;
            print("" + small + " " + 7 / 2 + " " + 7 / 2.0f);
        }
    "#;
    assert_eq!(printed(source), ["30310", "139", "0 3 3.5"]);
}

#[test]
fn functions_return_through_their_arguments() {
    let source = r#"
        namespace Tools {
            enum Kind { First, Second = 5, Third }
            void Split(int value, int &out tens, int &out ones = void) { tens = value / 10; ones = value % 10; }
            int Pick(int a, int b = 4) { return a * b; }
            int Pick(const string &in text) { return text.Length; }
        }
        funcdef bool Less(const string &in a, const string &in b);
        void Main() {
            int tens, ones;
            Tools::Split(42, tens, ones);
            print("" + tens + ones + Tools::Pick(2) + Tools::Pick("abc") + Tools::Pick(2, b: 1));
            print(tostring(Tools::Kind::Third) + int(Tools::Kind::Third));
            string[] names = {"ccc", "a", "bb"};
            names.Sort(function(a, b) { return a.Length < b.Length; });
            string all;
            foreach (string name : names) all += name;
            print(all);
            dictionary known = {{"x", 3}};
            int found = 0;
            if (known.Get("x", found)) print("" + found + known.Exists("y"));
            switch (found) { case 1: print("one"); break; case 3: print("three"); default: print("more"); }
        }
    "#;
    assert_eq!(printed(source), ["42832", "Third6", "abbccc", "3false", "three", "more"]);
}

#[test]
fn coroutines_wait_and_errors_are_caught() {
    let source = r#"
        void Other(ref@ data) { print("other"); yield(); print("other again"); }
        void Main() {
            auto other = startnew(Other, null);
            await(other);
            for (int i = 0; i < 5; i++) {
                try {
                    if (i == 1) continue;
                    if (i == 2) break;
                    int[] empty;
                    empty[3] = 1;
                } catch {
                    print("caught " + getExceptionInfo().Contains("outside"));
                }
            }
            throw("the end");
        }
    "#;
    let printed = printed(source);
    assert_eq!(printed[..3], ["other", "other again", "caught true"]);
    assert!(printed[3].contains("test.as:16 (Main)") && printed[3].contains("the end"), "{}", printed[3]);
}

#[test]
fn endless_scripts_are_stopped() {
    let printed = printed("void Main() { while (true) {} }");
    assert!(printed[0].contains("too long"), "{}", printed[0]);
}

#[test]
fn the_length_of_a_text_is_signed() {
    assert_eq!(printed(r#"void Main() { print("" + ("ab".Length - 4)); }"#), ["-2"]);
}
