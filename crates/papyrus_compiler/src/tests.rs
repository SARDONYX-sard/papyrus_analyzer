use std::{path::PathBuf, sync::Arc};

use expect_test::{Expect, expect};
use papyrus_ide::Workspace;
use papyrus_pex::{PexFile, disasm::DisasmOptions};

use crate::{CompileError, CompileOptions, compile};

fn check(src: &str, options: CompileOptions, expect: Expect) {
    let mut ws = Workspace::new();
    let file = ws.set_open(PathBuf::from("/ws/T.psc"), Arc::from(src), 0);
    let pex = match compile(&ws, file, &options) {
        Ok(pex) => pex,
        Err(e) => panic!("{e:?}"),
    };
    // Through the bytes, to check that the file is well formed.
    let bytes = pex.to_bytes().unwrap();
    let pex = PexFile::from_bytes(&bytes).unwrap();
    let text = papyrus_pex::disasm::disassemble(
        &pex,
        DisasmOptions { skip_header: true, skip_lines: false },
    );
    // Only the code: the tables are covered by the comparisons with the
    // official compiler.
    let code: String = text
        .lines()
        .filter(|l| {
            let t = l.trim_start();
            !t.starts_with('.') || t.starts_with(".function") || t.starts_with(".local")
        })
        .map(|l| format!("{}\n", l.trim_start()))
        .collect();
    expect.assert_eq(&code);
}

#[test]
fn expressions_and_control_flow() {
    check(
        r#"ScriptName T
Int counter = 1
Int Property Count Auto
Float Function Mix(Int i, Float f)
    Float r = i * f
    r -= 1
    Return -r
EndFunction
Function Run(Int n)
    While n > 0 && counter != 3
        If n % 2 == 0
            Count += 1
        ElseIf n < 10
            counter = Add(n)
        Else
            Return
        EndIf
        n -= 1
    EndWhile
EndFunction
Int Function Add(Int a, Int b = 2) Global
    Return a + b
EndFunction
"#,
        CompileOptions::default(),
        expect![[r#"
            .function Mix
            .localTable
            .local ::temp0 Float
            .local r Float
            CAST ::temp0 i ;@line 5
            FMUL ::temp0 ::temp0 f ;@line 5
            ASSIGN r ::temp0 ;@line 5
            CAST ::temp0 1 ;@line 6
            FSUB ::temp0 r ::temp0 ;@line 6
            ASSIGN r ::temp0 ;@line 6
            FNEG ::temp0 r ;@line 7
            RETURN ::temp0 ;@line 7
            .function Run
            .localTable
            .local ::temp1 Bool
            .local ::temp2 Bool
            .local ::temp3 Int
            .local ::temp4 Bool
            label0:
            COMPAREGT ::temp1 n 0 ;@line 10
            CAST ::temp1 ::temp1 ;@line 10
            JUMPF ::temp1 label1 ;@line 10
            COMPAREEQ ::temp2 counter 3 ;@line 10
            NOT ::temp2 ::temp2 ;@line 10
            CAST ::temp1 ::temp2 ;@line 10
            label1:
            JUMPF ::temp1 label5 ;@line 10
            IMOD ::temp3 n 2 ;@line 11
            COMPAREEQ ::temp2 ::temp3 0 ;@line 11
            JUMPF ::temp2 label2 ;@line 11
            IADD ::temp3 ::Count_var 1 ;@line 12
            ASSIGN ::Count_var ::temp3 ;@line 12
            JUMP label4 ;@line 12
            label2:
            COMPARELT ::temp4 n 10 ;@line 13
            JUMPF ::temp4 label3 ;@line 13
            CALLSTATIC T Add ::temp3 2 n 2 ;@line 14
            ASSIGN counter ::temp3 ;@line 14
            JUMP label4 ;@line 14
            label3:
            RETURN none ;@line 16
            label4:
            ISUB ::temp3 n 1 ;@line 18
            ASSIGN n ::temp3 ;@line 18
            JUMP label0 ;@line 18
            label5:
            .function Add static
            .localTable
            .local ::temp5 Int
            IADD ::temp5 a b ;@line 22
            RETURN ::temp5 ;@line 22
            .function GotoState
            .localTable
            .local ::NoneVar None
            CALLMETHOD onEndState self ::NoneVar 0
            ASSIGN ::State newState
            CALLMETHOD onBeginState self ::NoneVar 0
            .function GetState
            .localTable
            RETURN ::State
        "#]],
    );
}

#[test]
fn optimizations() {
    check(
        r#"ScriptName T
Float Function F(Float x)
    If x > 1
        Return x - 1
    EndIf
    Return x
EndFunction
"#,
        CompileOptions { optimize: true, ..CompileOptions::default() },
        expect![[r#"
            .function F
            .localTable
            .local ::temp0 Float
            .local ::temp1 Bool
            COMPAREGT ::temp1 x 1.0 ;@line 3
            JUMPF ::temp1 label0 ;@line 3
            FSUB ::temp0 x 1.0 ;@line 4
            RETURN ::temp0 ;@line 4
            label0:
            RETURN x ;@line 6
            .function GotoState
            .localTable
            .local ::NoneVar None
            CALLMETHOD onEndState self ::NoneVar 0
            ASSIGN ::State newState
            CALLMETHOD onBeginState self ::NoneVar 0
            .function GetState
            .localTable
            RETURN ::State
        "#]],
    );
}

#[test]
fn header_follows_the_options() {
    let mut ws = Workspace::new();
    let file = ws.set_open(PathBuf::from("/ws/T.psc"), Arc::from("ScriptName T\n"), 0);
    let header = crate::PexHeader {
        user: Some(String::new()),
        computer: Some("CI".to_owned()),
        time: Some(1_706_702_400),
        source_time: Some(42),
    };
    let options = CompileOptions { header, ..CompileOptions::default() };
    let bytes = compile(&ws, file, &options).unwrap().to_bytes().unwrap();
    let pex = PexFile::from_bytes(&bytes).unwrap();
    assert_eq!(pex.user_name.decode(), "");
    assert_eq!(pex.machine_name.decode(), "CI");
    assert_eq!(pex.compilation_time, 1_706_702_400);
    assert_eq!(pex.debug_info.unwrap().modification_time, 42);
    // The same options, the same bytes.
    assert_eq!(compile(&ws, file, &options).unwrap().to_bytes().unwrap(), bytes);
}

/// The errors of a script that is alone in the workspace: no game scripts.
fn errors_alone(src: &str) -> Vec<String> {
    let mut ws = Workspace::new();
    let file = ws.set_open(PathBuf::from("/ws/T.psc"), Arc::from(src), 0);
    match compile(&ws, file, &CompileOptions::default()) {
        Ok(_) => Vec::new(),
        Err(CompileError::Diagnostics(errors)) => errors.into_iter().map(|e| e.message).collect(),
        Err(CompileError::Unreadable) => panic!("unreadable"),
    }
}

/// Names and types are checked without the game scripts too. A script that
/// compiled with `Return None` for the call of an unknown function did
/// something else in the game than its source says.
#[test]
fn unknown_names_are_errors_without_the_game_scripts() {
    let twice = "Int Function Twice(Int x)\n    Return Add(x, x)\nEndFunction\n";
    let errors = errors_alone(&format!("ScriptName T extends Base\n{twice}"));
    assert!(errors.iter().any(|e| e == "unknown script `Base`"), "{errors:?}");
    let errors = errors_alone(&format!("ScriptName T\n{twice}"));
    assert!(errors.iter().any(|e| e.contains("Add")), "{errors:?}");
    let errors = errors_alone("ScriptName T\nInt Function F()\n    Return \"text\"\nEndFunction\n");
    assert_eq!(errors.len(), 1, "{errors:?}");

    // What needs no other script compiles.
    let add = "Int Function Add(Int a, Int b)\n    Return a + b\nEndFunction\n";
    assert_eq!(errors_alone(&format!("ScriptName T\n{twice}{add}")), [""; 0]);
}

/// Imports from memory, counting what is asked.
struct Game(std::cell::RefCell<Vec<String>>);

impl crate::ScriptSource for Game {
    fn names(&self) -> Vec<String> {
        ["Form", "ObjectReference", "Unused", "Broken"].map(str::to_owned).to_vec()
    }

    fn text(&self, name: &str) -> Option<String> {
        self.0.borrow_mut().push(name.to_owned());
        let text = match name {
            "Form" => "ScriptName Form\nInt Function GetFormID() Native\n",
            "ObjectReference" => "ScriptName ObjectReference extends Form\n",
            _ => return None,
        };
        Some(text.to_owned())
    }
}

#[test]
fn request_from_memory() {
    let game = Game(Default::default());
    let request = |scripts| crate::CompileRequest {
        scripts,
        imports: vec![crate::Import::Scripts(&game)],
        flags: None,
        options: CompileOptions {
            header: crate::PexHeader::reproducible(),
            ..CompileOptions::default()
        },
    };
    let a = "ScriptName A extends ObjectReference\nInt Function F(B other)\n    \
             Return GetFormID() + other.G()\nEndFunction\n";
    let b = "ScriptName B\nInt Function G()\n    Return 1\nEndFunction\n";
    let bad = "ScriptName Bad\nInt Function G()\n    Return Missing()\nEndFunction\n";
    let mut results = request(vec![
        crate::SourceFile::new("src/A.psc", a),
        crate::SourceFile::new("src/Bad.psc", bad),
        crate::SourceFile::new("src/B.psc", b),
    ])
    .compile()
    .into_iter();

    // In the order of the scripts, a failure not stopping the others.
    let first = results.next().unwrap().unwrap();
    assert_eq!(first.name, "A");
    assert_eq!(first.pex.src_file_name.decode(), "A.psc");
    assert_eq!(first.pex.user_name.decode(), "");
    let errors = results.next().unwrap().unwrap_err();
    assert_eq!(errors.path, PathBuf::from("src/Bad.psc"));
    assert_eq!((errors.errors[0].line, errors.errors[0].column), (3, 12), "{errors}");
    assert!(errors.to_string().starts_with("src/Bad.psc(3,12): "), "{errors}");
    assert_eq!(results.next().unwrap().unwrap().name, "B");
    assert!(results.next().is_none());

    // Only what the scripts need, once.
    let mut asked = game.0.borrow().clone();
    asked.sort();
    assert_eq!(asked, ["Form", "ObjectReference"]);

    // A script that cannot be read is unknown.
    let c = crate::SourceFile::new(
        "C.psc",
        "ScriptName C\nBroken Property P Auto\nInt Function F()\n    Return P.X()\nEndFunction\n",
    );
    assert!(request(vec![c]).compile().remove(0).is_err());
}
