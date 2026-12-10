//! Molang language and 2.x evaluation semantics.

use std::collections::BTreeSet;

use voxel_ysm::molang::{Env, MolangError, Program, VariableLayout, Variables};
use voxel_ysm::{EntityState, MainState};

/// Compiles `src` and evaluates it once against `state` in main state `main`.
fn eval(
    src: &str,
    state: &EntityState,
    main: MainState,
    legacy: bool,
) -> (f32, BTreeSet<String>) {
    let mut layout = VariableLayout::default();
    let mut unknown = BTreeSet::new();
    let program =
        Program::compile(src, &mut layout, &mut unknown).expect("compiles");
    let mut vars = Variables::new(&layout);
    let mut rng = fastrand::Rng::with_seed(7);
    let mut env = Env::builder()
        .vars(&mut vars)
        .state(state)
        .main(main)
        .anim_time(0.)
        .rng(&mut rng)
        .legacy_division(legacy)
        .build();
    (program.eval(&mut env), unknown)
}

/// Evaluates `src` against a default entity standing idle.
fn run(src: &str, legacy: bool) -> f32 {
    eval(src, &EntityState::default(), MainState::Idle, legacy).0
}

/// Operators, scopes and statements follow the 2.x language.
#[test]
fn language_basics() {
    assert_eq!(run("1 + 2 * 3", false), 7.0);
    assert_eq!(run("v.a = 0; v.a ?? 5", false), 0.0);
    assert_eq!(run("v.b ?? 5", false), 5.0);
    assert_eq!(run("0 ? 1", false), 0.0);
    assert_eq!(run("1 ? 2 : 3", false), 2.0);
    assert_eq!(run("1 / 0", true), 0.0);
    assert_eq!(run("Math.Abs(-1)", false), 1.0);
    assert_eq!(run("'a' == 'a'", false), 1.0);
    assert_eq!(run("'a' == 'b'", false), 0.0);
    assert_eq!(
        run(
            "t.n = 0; loop(2000, { t.n = t.n + 1; }); return t.n;",
            false
        ),
        1024.0
    );
    assert_eq!(run("math.cos(180)", false), -1.0);
    assert_eq!(run("math.clamp(5, 0, 2) + math.mod(7, 3)", false), 3.0);
    assert_eq!(run("!0 && (2 >= 2) || 0", false), 1.0);
    assert_eq!(run("v.x = 3; v.x * 2", false), 6.0);
    assert_eq!(run("(1 ? (15)) + (0 ? (9));", false), 15.0);
    assert_eq!(run("return 4; 5", false), 4.0);
    assert_eq!(run("-2 - -3", false), 1.0);
    assert_eq!(run("1 < 2 ? 10 : 20", false), 10.0);
    assert_eq!(run("// comment\n3", false), 3.0);
    assert_eq!(run("1 > 0 ? 2 : 3 ? 4 : 5", false), 2.0);
}

/// A name no builtin answers reads 0 and is reported once.
#[test]
fn unknown_builtins_are_zero_and_reported() {
    let (value, unknown) = eval(
        "q.unknown_thing + 1",
        &EntityState::default(),
        MainState::Idle,
        false,
    );
    assert_eq!(value, 1.0);
    assert_eq!(unknown.into_iter().collect::<Vec<_>>(), ["q.unknown_thing"]);
}

/// Context and function names that SP1 leaves out read 0 without a report.
#[test]
fn context_and_functions_are_silent_zero() {
    let (value, unknown) = eval(
        "c.item + fn.thing(1) + 2",
        &EntityState::default(),
        MainState::Idle,
        false,
    );
    assert_eq!(value, 2.0);
    assert!(unknown.is_empty(), "{unknown:?}");
}

/// Entity variables persist from one program to the next.
#[test]
fn variables_persist_between_programs() {
    let mut layout = VariableLayout::default();
    let mut unknown = BTreeSet::new();
    let set = Program::compile("v.k = 4", &mut layout, &mut unknown)
        .expect("compiles");
    let read = Program::compile("v.K + 1", &mut layout, &mut unknown)
        .expect("compiles");
    let mut vars = Variables::new(&layout);
    let state = EntityState::default();
    let mut rng = fastrand::Rng::with_seed(1);
    let mut env = Env::builder()
        .vars(&mut vars)
        .state(&state)
        .main(MainState::Idle)
        .anim_time(0.)
        .rng(&mut rng)
        .legacy_division(false)
        .build();
    set.eval(&mut env);
    assert_eq!(read.eval(&mut env), 5.0);
}

/// Query, YSM and controller builtins read the entity's state.
#[test]
fn state_builtins_read_entity_state() {
    let state = EntityState::builder()
        .ground_speed(3.)
        .head_pitch(10.)
        .build();
    let (value, unknown) = eval(
        "q.ground_speed + ysm.head_pitch + query.is_on_ground",
        &state,
        MainState::Walk,
        false,
    );
    assert_eq!(value, 13.0);
    assert!(unknown.is_empty(), "{unknown:?}");
    let walk = |src| eval(src, &state, MainState::Walk, false).0;
    assert_eq!(walk("ctrl.walk"), 1.0);
    assert_eq!(walk("ctrl.idle"), 0.0);
    assert_eq!(walk("ctrl.elytra_fly"), 0.0);
    assert_eq!(walk("ysm.second_order('hair', 7, 1, 1)"), 7.0);
    assert_eq!(walk("ysm.is_player + ysm.elytra_rot_z"), 1.0);
}

/// Malformed source is an error, not a silent zero.
#[test]
fn syntax_errors_are_errors() {
    let mut layout = VariableLayout::default();
    let mut unknown = BTreeSet::new();
    assert!(matches!(
        Program::compile("1 +", &mut layout, &mut unknown),
        Err(MolangError::Parse { .. })
    ));
    assert!(matches!(
        Program::compile("1 $ 2", &mut layout, &mut unknown),
        Err(MolangError::Lex { .. })
    ));
}

/// Numeric literals fold to constants so keyframes skip evaluation.
#[test]
fn literals_fold_to_constants() {
    let mut layout = VariableLayout::default();
    let mut unknown = BTreeSet::new();
    let literal =
        Program::compile("-12.5", &mut layout, &mut unknown).expect("ok");
    assert_eq!(literal.constant(), Some(-12.5));
    let expr =
        Program::compile("q.anim_time", &mut layout, &mut unknown).expect("ok");
    assert_eq!(expr.constant(), None);
}

/// Programs sharing one model's layout, evaluated frame by frame for one entity.
struct Frames {
    /// The programs, in evaluation order.
    programs: Vec<Program>,
    /// The entity's variables and systems.
    vars: Variables,
    /// The entity's random source.
    rng: fastrand::Rng,
}

impl Frames {
    /// Compiles `sources` against `layout`.
    fn new(layout: &mut VariableLayout, sources: &[&str]) -> Self {
        let mut unknown = BTreeSet::new();
        let programs = sources
            .iter()
            .map(|src| {
                Program::compile(src, layout, &mut unknown).expect("compiles")
            })
            .collect();
        Self {
            programs,
            vars: Variables::new(layout),
            rng: fastrand::Rng::with_seed(3),
        }
    }

    /// Runs one frame `dt` seconds long at `ground_speed`, giving each program's value.
    fn frame(&mut self, ground_speed: f32, dt: f32) -> Vec<f32> {
        self.vars.begin(dt);
        let state = EntityState::builder().ground_speed(ground_speed).build();
        let mut env = Env::builder()
            .vars(&mut self.vars)
            .state(&state)
            .main(MainState::Idle)
            .anim_time(0.)
            .rng(&mut self.rng)
            .legacy_division(false)
            .build();
        self.programs.iter().map(|p| p.eval(&mut env)).collect()
    }
}

/// A second-order system trails a jump in its input, then settles on it.
#[test]
fn second_order_lags_its_input() {
    let mut layout = VariableLayout::default();
    let mut frames = Frames::new(
        &mut layout,
        &["ysm.second_order('hair', q.ground_speed, 2, 0.5, 0)"],
    );
    assert_eq!(frames.frame(0., 0.05), [0.]);
    // The step's first frame only gathers speed; the second has moved.
    frames.frame(10., 0.05);
    let lagging = frames.frame(10., 0.05)[0];
    assert!(lagging > 0. && lagging < 10., "{lagging}");
    let mut last = lagging;
    for _ in 0..200 {
        last = frames.frame(10., 0.05)[0];
    }
    assert!((last - 10.).abs() < 0.01, "{last}");
}

/// The same call in two programs is one system, advanced once per frame.
#[test]
fn same_name_shares_state() {
    let mut layout = VariableLayout::default();
    let mut frames = Frames::new(
        &mut layout,
        &[
            "ysm.second_order('胸部', q.ground_speed, 2, 0.5, 0)",
            "2 * ysm.second_order('胸部', q.ground_speed, 2, 0.5, 0)",
        ],
    );
    frames.frame(0., 0.05);
    let mut one = 0.;
    for _ in 0..10 {
        let [first, second] = frames.frame(10., 0.05)[..] else {
            panic!("two programs");
        };
        assert_eq!(second, 2. * first);
        one = first;
    }
    assert!(one > 0. && one < 10., "{one}");
}

/// A system named by anything but a string literal passes its input through.
#[test]
fn non_literal_name_passes_input() {
    let mut layout = VariableLayout::default();
    let mut frames =
        Frames::new(&mut layout, &["ysm.second_order(v.n, 7, 2, 0.5, 0)"]);
    for _ in 0..5 {
        assert_eq!(frames.frame(0., 0.05), [7.]);
    }
}

/// A name used by both orders gives two systems, each finite.
#[test]
fn mixed_kinds_stay_apart() {
    let mut layout = VariableLayout::default();
    let mut frames = Frames::new(
        &mut layout,
        &[
            "ysm.second_order('x', q.ground_speed, 2, 0.5, 0)",
            "ysm.first_order('x', q.ground_speed, 3)",
        ],
    );
    frames.frame(0., 0.05);
    for _ in 0..10 {
        let [second, first] = frames.frame(1., 0.05)[..] else {
            panic!("two programs");
        };
        assert!(second.is_finite() && first.is_finite());
    }
}

/// Calls sharing a name but not an input follow their own inputs, as the default model's
/// mirrored hair expects; calls alike in every argument still share one system.
#[test]
fn same_name_with_other_inputs_stays_apart() {
    let mut layout = VariableLayout::default();
    let mut frames = Frames::new(
        &mut layout,
        &[
            "ysm.second_order('hair', -q.ground_speed, 2, 0.5, 0)",
            "ysm.second_order('hair', q.ground_speed, 2, 0.5, 0)",
        ],
    );
    frames.frame(0., 0.05);
    for _ in 0..10 {
        let [mirrored, plain] = frames.frame(10., 0.05)[..] else {
            panic!("two programs");
        };
        assert_eq!(mirrored, -plain);
    }
}
