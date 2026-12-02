use super::*;

/// Supplies owned coarse cells and fixed anchors for small, explicitly connected drainage trees.
fn synthetic_planner<F: Fn(Point) -> Landform>(raw: F) -> Planner<F> {
    let sample = &raw;
    let nodes = (-2..=22)
        .flat_map(|x| {
            (-2..=22).map(move |z| {
                let anchor = (32 * x + 16, 32 * z + 16);
                (
                    (x, z),
                    Node {
                        anchor,
                        land: sample(anchor),
                    },
                )
            })
        })
        .collect();
    Planner::builder()
        .seed(17)
        .sea(48)
        .perched(false)
        .raw(raw)
        .nodes(nodes)
        .samples(HashMap::new())
        .build()
}

/// A bend retry leaves a remote tributary intact, and pruning one arm gives the same banks and grades as a fresh plan.
#[test]
fn retry_preserves_unaffected_reaches_and_matches_fresh_banks() {
    let raw = |p: Point| Landform::dry(50 + (p.0 + p.1).rem_euclid(3));
    let mut planner = synthetic_planner(raw);
    let outlet = Outlet {
        root: (0, 0),
        level: 48,
        terminal: Terminal::Sea((16, -16)),
    };
    let mut order = vec![((0, 0), (0, 0))];
    order.extend((1..=20).map(|i| ((i, 0), (i - 1, 0))));
    order.extend((1..=20).map(|i| ((0, i), (0, i - 1))));
    let mut route = Routing::new(&planner, &outlet, &order);
    let all = (0..order.len()).collect();
    let banks = route.refresh_geometry(&mut planner, &all);
    route.refresh_banks(&mut planner, &banks);
    let remote = route.reaches[&25].ground.as_ptr();

    for attempt in 1..=4 {
        let dirty = route.retry(&BTreeSet::from([5]));
        if attempt < 4 {
            assert_eq!(
                dirty,
                BTreeSet::from([5]),
                "a bend changes only its own curve"
            );
            assert_eq!(route.stations[0].area, 41);
        } else {
            assert_eq!(
                route.stations[0].area, 25,
                "the rejected arm loses its entire upstream area"
            );
        }
        let banks = route.refresh_geometry(&mut planner, &dirty);
        assert!(
            !banks.contains(&25),
            "the remote arm's banks do not intersect this edit"
        );
        route.refresh_banks(&mut planner, &banks);
        assert_eq!(route.reaches[&25].ground.as_ptr(), remote);

        // Reconstruct all geometry independently with the same surviving tree and chosen bend.
        let surviving: Vec<_> = order
            .iter()
            .copied()
            .filter(|&(p, _)| attempt < 4 || p.0 < 5)
            .collect();
        let mut fresh = Routing::new(&planner, &outlet, &surviving);
        if attempt < 4 {
            fresh.stations[5].variant = attempt;
        }
        let banks = fresh
            .refresh_geometry(&mut planner, &(0..surviving.len()).collect());
        fresh.refresh_banks(&mut planner, &banks);
        let grades = |r: &Routing<'_>| {
            r.solve()
                .unwrap()
                .into_iter()
                .map(|(i, profile)| {
                    (
                        r.stations[i].cell,
                        (r.reaches[&i].banks.clone(), profile.levels),
                    )
                })
                .collect::<BTreeMap<_, _>>()
        };
        assert_eq!(grades(&route), grades(&fresh));
    }
}

/// Removing one diagonal reveals banks halfway along the crossing diagonal, away from either confluence.
#[test]
fn rejected_diagonal_reexposes_banks_of_intersecting_reach() {
    let mut planner = synthetic_planner(|_| Landform::dry(54));
    let outlet = Outlet {
        root: (0, 0),
        level: 48,
        terminal: Terminal::Sea((16, -16)),
    };
    let mut order = vec![
        ((0, 0), (0, 0)),
        ((1, 1), (0, 0)),
        ((1, 0), (0, 0)),
        ((0, 1), (1, 0)),
    ];
    order.extend((2..=12).map(|x| ((x, 1), (x - 1, 1))));
    order.extend((2..=12).map(|z| ((0, z), (0, z - 1))));
    let mut route = Routing::new(&planner, &outlet, &order);
    route.stations[1].variant = 3;
    let all = (0..order.len()).collect();
    let banks = route.refresh_geometry(&mut planner, &all);
    route.refresh_banks(&mut planner, &banks);
    let dirty = route.retry(&BTreeSet::from([1]));
    assert!(
        !dirty.contains(&3),
        "the crossing reach keeps its own shape and both tangents"
    );
    let banks = route.refresh_geometry(&mut planner, &dirty);
    assert!(
        banks.contains(&3),
        "pruning the other diagonal exposes new bank columns"
    );
}
