//! Which test a cursor is in, by a query from a plugin.

use hefest_core::config::lsp::language_key;
use hefest_core::model::task::TestAt;
use hefest_core::plugin::TestQuery;
use ropey::Rope;
use tree_sitter::{Query, QueryCursor, StreamingIterator};

use crate::syntax::{Lang, RopeProvider, parse_now};

fn language(query: &TestQuery) -> Option<Lang> {
    let named = |l: &&Lang| language_key(l.name()) == query.language;
    Lang::ALL.iter().find(named).copied()
}

/// What is wrong with a query, if anything.
pub fn check(query: &TestQuery) -> Result<(), String> {
    let lang = language(query).ok_or(format!("no language {}", query.language))?;
    let (config, _) = parse_now(lang, &Rope::new()).ok_or("it cannot be read".to_string())?;
    Query::new(config.language(), &query.query)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Something with a name, and where it is in bytes.
struct Named {
    from: usize,
    to: usize,
    name: String,
}

/// The test around a 0-based line and char column of a file in `lang`, or its class if the
/// cursor is between tests. Nothing in a class without any.
pub fn test_at(
    find: &TestQuery,
    lang: Lang,
    rope: &Rope,
    (line, col): (usize, usize),
) -> Option<TestAt> {
    if language(find) != Some(lang) {
        return None;
    }
    let (config, tree) = parse_now(lang, rope)?;
    let query = Query::new(config.language(), &find.query).ok()?;
    let (mut tests, mut classes, mut spaces, mut file) = (vec![], vec![], vec![], None);
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(&query, tree.root_node(), RopeProvider(rope));
    while let Some(m) = matches.next() {
        let get = |name: &str| {
            let index = query.capture_index_for_name(name)?;
            let mut all = m.captures().iter();
            all.find(|c| c.index == index).map(|c| c.node)
        };
        let text = |name: &str| {
            let range = get(name)?.byte_range();
            Some(rope.get_byte_slice(range)?.to_string())
        };
        for (kind, list) in [
            ("test", &mut tests),
            ("class", &mut classes),
            ("space", &mut spaces),
        ] {
            if let (Some(node), Some(name)) = (get(kind), text(&format!("{kind}.name"))) {
                let (from, to) = (node.start_byte(), node.end_byte());
                list.push(Named { from, to, name });
            }
        }
        file = file.or_else(|| text("file.name"));
    }

    let line_text = rope.get_line(line)?;
    // An indent belongs to what comes after it.
    let indent = line_text.chars().take_while(|c| c.is_whitespace()).count();
    let len = crate::graphemes::line_len_without_break(line_text);
    let col = col.max(indent).min(len);
    let byte = rope.char_to_byte(rope.line_to_char(line) + col);
    // What is around a place, the outermost first.
    let around = |all: &[Named], at: usize| {
        let mut out: Vec<usize> = (0..all.len())
            .filter(|i| all[*i].from <= at && at < all[*i].to)
            .collect();
        out.sort_by_key(|i| all[*i].from);
        out
    };
    let outer = around(&classes, byte);
    let own = outer.last();
    // Only this class's own: not those of a class inside it.
    let mine = |t: &&Named| around(&classes, t.from).last() == own;
    if !tests.iter().any(|t| mine(&t)) {
        return None;
    }
    let inside = |t: &&Named| t.from <= byte && byte < t.to;
    let test = tests.iter().filter(mine).rfind(inside);
    let join = |all: &[Named], which: &[usize], sign: &str| {
        let names: Vec<&str> = which.iter().map(|i| all[*i].name.as_str()).collect();
        names.join(sign)
    };
    let mut full: Vec<String> = file.into_iter().collect();
    full.extend(
        around(&spaces, byte)
            .iter()
            .map(|i| spaces[*i].name.clone()),
    );
    if !outer.is_empty() {
        full.push(join(&classes, &outer, &find.nested));
    }
    Some(TestAt {
        class: full.join(&find.between),
        short: own.map(|i| classes[*i].name.clone()).unwrap_or_default(),
        test: test.map(|t| t.name.clone()),
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use hefest_core::plugin::Plugins;

    fn dotnet() -> TestQuery {
        let plugin = Plugins::built_in().iter().find(|p| p.name == "dotnet");
        plugin.unwrap().projects[0].tests.clone().unwrap()
    }

    #[test]
    fn the_queries_of_built_in_plugins_can_be_used() {
        let all = Plugins::built_in().iter().flat_map(|p| &p.projects);
        for q in all.filter_map(|p| p.tests.as_ref()) {
            assert_eq!(check(q), Ok(()));
        }
        let mut bad = dotnet();
        bad.query = "(nothing_like_it) @test".into();
        assert!(check(&bad).is_err());
        assert!(test_at(&bad, Lang::CSharp, &Rope::from_str("class A { }"), (0, 0)).is_none());
    }

    #[test]
    fn finds_the_test_at_the_cursor() {
        let text = "using Xunit;\nnamespace Shop.Tests;\n\npublic class CartTests\n{\n    int x;\n\n    [Fact]\n    public void Adds_up()\n    {\n        Assert.True(true);\n    }\n\n    void Help() { }\n\n    class Inner\n    {\n        [Xunit.TheoryAttribute, Trait(\"a\", \"b\")]\n        public async Task Many(int n) { }\n    }\n}\n\nclass Plain { void Go() { } }\n";
        let rope = Rope::from_str(text);
        let query = dotnet();
        let at = |line| {
            let found = test_at(&query, Lang::CSharp, &rope, (line, 0));
            found.map(|t| (t.class, t.test))
        };
        let cart = "Shop.Tests.CartTests".to_string();
        assert_eq!(at(10), Some((cart.clone(), Some("Adds_up".into()))));
        assert_eq!(
            at(7),
            Some((cart.clone(), Some("Adds_up".into()))),
            "its attribute"
        );
        assert_eq!(at(5), Some((cart.clone(), None)));
        assert_eq!(at(13), Some((cart, None)), "a helper is no test");
        let inner = "Shop.Tests.CartTests+Inner".to_string();
        assert_eq!(at(18), Some((inner, Some("Many".into()))));
        assert_eq!(at(22), None);
        assert_eq!(at(0), None);
        assert!(test_at(&query, Lang::Java, &rope, (10, 0)).is_none());

        let block = Rope::from_str("namespace A.B { class C { [Test] void D() { } } }");
        let found = test_at(&query, Lang::CSharp, &block, (0, 40)).unwrap();
        assert_eq!((found.class.as_str(), found.short.as_str()), ("A.B.C", "C"));
        assert_eq!(found.test.as_deref(), Some("D"));
    }
}
