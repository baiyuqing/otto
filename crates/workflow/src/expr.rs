//! The expression language of `depends` and `when`.
//!
//! `depends` is a boolean expression over sibling task results:
//! `a && (b.Failed || !c.Succeeded)`. A bare task name means
//! `task.Succeeded || task.Skipped`. Results are `Succeeded`, `Failed`,
//! `Errored`, `Skipped`, `Omitted`, `AnySucceeded` and `AllFailed`.
//!
//! `when` compares literals: `"{{steps.flip.outputs.result}}" == heads`,
//! `{{inputs.parameters.n}} > 3 && !false`. It is lexed *before*
//! `{{...}}` substitution: a placeholder is part of the word or string
//! token it sits in, so a substituted value is always one literal and can
//! never add an operator. Two literals that both read as numbers compare
//! numerically, otherwise as strings. There is no function call, field
//! access or arithmetic.

use std::collections::BTreeSet;

/// The longest expression accepted, in bytes.
pub const MAX_EXPRESSION_BYTES: usize = 4096;
const MAX_DEPTH: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    /// A bare word, possibly containing `{{...}}` placeholders.
    Word(String),
    /// A quoted string's raw content (escapes already decoded), possibly
    /// containing placeholders.
    Str(String),
    And,
    Or,
    Not,
    Open,
    Close,
    Cmp(Cmp),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cmp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

fn lex(source: &str) -> Result<Vec<Token>, String> {
    if source.len() > MAX_EXPRESSION_BYTES {
        return Err("expression is too long".into());
    }
    let chars: Vec<char> = source.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        match c {
            c if c.is_whitespace() => i += 1,
            '(' => {
                tokens.push(Token::Open);
                i += 1;
            }
            ')' => {
                tokens.push(Token::Close);
                i += 1;
            }
            '&' if next == Some('&') => {
                tokens.push(Token::And);
                i += 2;
            }
            '|' if next == Some('|') => {
                tokens.push(Token::Or);
                i += 2;
            }
            '=' if next == Some('=') => {
                tokens.push(Token::Cmp(Cmp::Eq));
                i += 2;
            }
            '!' if next == Some('=') => {
                tokens.push(Token::Cmp(Cmp::Ne));
                i += 2;
            }
            '!' => {
                tokens.push(Token::Not);
                i += 1;
            }
            '<' | '>' => {
                let or_equal = next == Some('=');
                tokens.push(Token::Cmp(match (c, or_equal) {
                    ('<', false) => Cmp::Lt,
                    ('<', true) => Cmp::Le,
                    ('>', false) => Cmp::Gt,
                    _ => Cmp::Ge,
                }));
                i += if or_equal { 2 } else { 1 };
            }
            '\'' | '"' => {
                let quote = c;
                let mut text = String::new();
                i += 1;
                loop {
                    match chars.get(i) {
                        None => return Err("unterminated string in expression".into()),
                        Some('\\') => {
                            match chars.get(i + 1) {
                                Some(escaped) => text.push(*escaped),
                                None => return Err("unterminated string in expression".into()),
                            }
                            i += 2;
                        }
                        Some(&ch) if ch == quote => {
                            i += 1;
                            break;
                        }
                        Some(&ch) => {
                            text.push(ch);
                            i += 1;
                        }
                    }
                }
                tokens.push(Token::Str(text));
            }
            _ => {
                let mut text = String::new();
                while i < chars.len() {
                    if chars[i] == '{' && chars.get(i + 1) == Some(&'{') {
                        let rest: String = chars[i..].iter().collect();
                        let end = rest.find("}}").ok_or("unterminated {{ in expression")?;
                        text.push_str(&rest[..end + 2]);
                        i += rest[..end + 2].chars().count();
                        continue;
                    }
                    let ch = chars[i];
                    if ch.is_whitespace() || "()&|=!<>'\"".contains(ch) {
                        break;
                    }
                    text.push(ch);
                    i += 1;
                }
                if text.is_empty() {
                    return Err(format!("unexpected character {c:?} in expression"));
                }
                tokens.push(Token::Word(text));
            }
        }
    }
    Ok(tokens)
}

/// A parsed expression. Leaves are literals for `when` and task results
/// for `depends`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expr {
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
    Compare(Literal, Cmp, Literal),
    Literal(Literal),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Literal {
    /// The text, with any `{{...}}` placeholders still in it.
    pub text: String,
    pub quoted: bool,
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
    depth: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }

    fn or(&mut self) -> Result<Expr, String> {
        let mut left = self.and()?;
        while self.peek() == Some(&Token::Or) {
            self.at += 1;
            left = Expr::Or(Box::new(left), Box::new(self.and()?));
        }
        Ok(left)
    }

    fn and(&mut self) -> Result<Expr, String> {
        let mut left = self.unary()?;
        while self.peek() == Some(&Token::And) {
            self.at += 1;
            left = Expr::And(Box::new(left), Box::new(self.unary()?));
        }
        Ok(left)
    }

    fn unary(&mut self) -> Result<Expr, String> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err("expression is nested too deeply".into());
        }
        let expr = match self.peek() {
            Some(Token::Not) => {
                self.at += 1;
                Expr::Not(Box::new(self.unary()?))
            }
            Some(Token::Open) => {
                self.at += 1;
                let inner = self.or()?;
                if self.peek() != Some(&Token::Close) {
                    return Err("missing ) in expression".into());
                }
                self.at += 1;
                inner
            }
            _ => {
                let left = self.literal()?;
                if let Some(Token::Cmp(op)) = self.peek().cloned() {
                    self.at += 1;
                    Expr::Compare(left, op, self.literal()?)
                } else {
                    Expr::Literal(left)
                }
            }
        };
        self.depth -= 1;
        Ok(expr)
    }

    fn literal(&mut self) -> Result<Literal, String> {
        let literal = match self.peek() {
            Some(Token::Word(text)) => Literal {
                text: text.clone(),
                quoted: false,
            },
            Some(Token::Str(text)) => Literal {
                text: text.clone(),
                quoted: true,
            },
            Some(other) => return Err(format!("unexpected {other:?} in expression")),
            None => return Err("expression ends early".into()),
        };
        self.at += 1;
        Ok(literal)
    }
}

pub fn parse(source: &str) -> Result<Expr, String> {
    let tokens = lex(source)?;
    if tokens.is_empty() {
        return Err("empty expression".into());
    }
    let mut parser = Parser {
        tokens,
        at: 0,
        depth: 0,
    };
    let expr = parser.or()?;
    if parser.at != parser.tokens.len() {
        return Err(format!(
            "unexpected {:?} in expression",
            parser.tokens[parser.at]
        ));
    }
    Ok(expr)
}

// ---------------------------------------------------------------- when

/// Evaluates a `when` expression. `render` substitutes the placeholders of
/// one literal.
pub fn eval_when(
    expr: &Expr,
    render: &mut dyn FnMut(&str) -> Result<String, String>,
) -> Result<bool, String> {
    Ok(match expr {
        Expr::And(a, b) => eval_when(a, render)? && eval_when(b, render)?,
        Expr::Or(a, b) => eval_when(a, render)? || eval_when(b, render)?,
        Expr::Not(a) => !eval_when(a, render)?,
        Expr::Literal(literal) => {
            let text = render(&literal.text)?;
            match text.trim() {
                "true" => true,
                "false" => false,
                other => return Err(format!("{other:?} is not true or false")),
            }
        }
        Expr::Compare(a, op, b) => {
            let a = render(&a.text)?;
            let b = render(&b.text)?;
            let ordering = match (a.trim().parse::<f64>(), b.trim().parse::<f64>()) {
                (Ok(x), Ok(y)) if x.is_finite() && y.is_finite() => {
                    x.partial_cmp(&y).ok_or("numbers cannot be compared")?
                }
                _ => a.cmp(&b),
            };
            use std::cmp::Ordering::*;
            match op {
                Cmp::Eq => ordering == Equal,
                Cmp::Ne => ordering != Equal,
                Cmp::Lt => ordering == Less,
                Cmp::Le => ordering != Greater,
                Cmp::Gt => ordering == Greater,
                Cmp::Ge => ordering != Less,
            }
        }
    })
}

// ------------------------------------------------------------- depends

/// The final result of a dependency as `depends` sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskResult {
    Succeeded,
    Failed,
    Errored,
    Skipped,
    Omitted,
}

/// What `depends` knows about one task: `None` while it has not finished;
/// for a task expanded with items, the results of every item.
pub struct TaskView {
    pub result: Option<TaskResult>,
    pub items: Option<Vec<TaskResult>>,
}

const RESULTS: [&str; 7] = [
    "Succeeded",
    "Failed",
    "Errored",
    "Skipped",
    "Omitted",
    "AnySucceeded",
    "AllFailed",
];

/// The task names a `depends` expression references, checking its syntax.
pub fn depends_tasks(expr: &Expr) -> Result<BTreeSet<String>, String> {
    let mut names = BTreeSet::new();
    collect(expr, &mut names)?;
    Ok(names)
}

/// The task names whose failure a `depends` expression handles: those it
/// references with `.Failed`, `.Errored` or `.AllFailed`.
pub fn depends_handles_failure(expr: &Expr) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    walk(expr, &mut |literal| {
        if let Some((task, result)) = literal.text.rsplit_once('.')
            && matches!(result, "Failed" | "Errored" | "AllFailed")
        {
            names.insert(task.to_string());
        }
    });
    names
}

fn walk(expr: &Expr, visit: &mut dyn FnMut(&Literal)) {
    match expr {
        Expr::And(a, b) | Expr::Or(a, b) => {
            walk(a, visit);
            walk(b, visit);
        }
        Expr::Not(a) => walk(a, visit),
        Expr::Literal(literal) => visit(literal),
        Expr::Compare(..) => {}
    }
}

fn collect(expr: &Expr, names: &mut BTreeSet<String>) -> Result<(), String> {
    match expr {
        Expr::And(a, b) | Expr::Or(a, b) => {
            collect(a, names)?;
            collect(b, names)
        }
        Expr::Not(a) => collect(a, names),
        Expr::Compare(..) => Err("depends cannot compare values; use task.Result".into()),
        Expr::Literal(literal) => {
            if literal.quoted || literal.text.contains("{{") {
                return Err("depends takes task names, not strings or {{...}}".into());
            }
            let (task, result) = match literal.text.rsplit_once('.') {
                Some((task, result)) => (task, Some(result)),
                None => (literal.text.as_str(), None),
            };
            if let Some(result) = result
                && !RESULTS.contains(&result)
            {
                return Err(format!(
                    "unknown task result .{result}; use one of {}",
                    RESULTS.join(", ")
                ));
            }
            names.insert(task.to_string());
            Ok(())
        }
    }
}

/// Evaluates `depends` once every referenced task has finished. Returns
/// `None` while some referenced task is still unfinished.
pub fn eval_depends(expr: &Expr, view: &dyn Fn(&str) -> Option<TaskView>) -> Option<bool> {
    Some(match expr {
        Expr::And(a, b) => eval_depends(a, view)? & eval_depends(b, view)?,
        Expr::Or(a, b) => eval_depends(a, view)? | eval_depends(b, view)?,
        Expr::Not(a) => !eval_depends(a, view)?,
        Expr::Compare(..) => false,
        Expr::Literal(literal) => {
            let (task, result) = match literal.text.rsplit_once('.') {
                Some((task, result)) => (task, result),
                None => (literal.text.as_str(), ""),
            };
            let state = view(task)?;
            let finished = state.result?;
            match result {
                "" => matches!(finished, TaskResult::Succeeded | TaskResult::Skipped),
                "Succeeded" => finished == TaskResult::Succeeded,
                "Failed" => finished == TaskResult::Failed,
                "Errored" => finished == TaskResult::Errored,
                "Skipped" => finished == TaskResult::Skipped,
                "Omitted" => finished == TaskResult::Omitted,
                "AnySucceeded" => state
                    .items
                    .unwrap_or_else(|| vec![finished])
                    .contains(&TaskResult::Succeeded),
                "AllFailed" => {
                    let items = state.items.unwrap_or_else(|| vec![finished]);
                    !items.is_empty()
                        && items
                            .iter()
                            .all(|r| matches!(r, TaskResult::Failed | TaskResult::Errored))
                }
                _ => false,
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn when(source: &str, values: &[(&str, &str)]) -> Result<bool, String> {
        let expr = parse(source)?;
        eval_when(&expr, &mut |text| {
            let mut out = text.to_string();
            for (name, value) in values {
                out = out.replace(&format!("{{{{{name}}}}}"), value);
            }
            Ok(out)
        })
    }

    #[test]
    fn when_compares_literals_numerically_or_as_strings() {
        assert!(when("{{x}} == heads", &[("x", "heads")]).unwrap());
        assert!(
            when(
                "'{{x}}' != tails && {{n}} > 9",
                &[("x", "heads"), ("n", "10")]
            )
            .unwrap()
        );
        assert!(!when("{{n}} > 9", &[("n", "8")]).unwrap());
        assert!(when("!(a == b) || false", &[]).unwrap());
        assert!(when("true", &[]).unwrap());
        assert!(when("maybe", &[]).is_err());
    }

    #[test]
    fn a_substituted_value_cannot_inject_operators() {
        // The whole value stays one literal: it is not equal to heads.
        assert!(!when("{{x}} == heads", &[("x", "tails || true == true")]).unwrap());
        assert!(!when("'{{x}}' == heads", &[("x", "x' || 'a' == 'a")]).unwrap());
    }

    #[test]
    fn depends_names_results_and_failure_handling() {
        let expr = parse("a && (b.Failed || !c.Succeeded)").unwrap();
        let names = depends_tasks(&expr).unwrap();
        assert_eq!(names.into_iter().collect::<Vec<_>>(), ["a", "b", "c"]);
        assert_eq!(
            depends_handles_failure(&expr)
                .into_iter()
                .collect::<Vec<_>>(),
            ["b"]
        );
        assert!(depends_tasks(&parse("a.Bogus").unwrap()).is_err());
        assert!(depends_tasks(&parse("a == b").unwrap()).is_err());

        let view = |state: &[(&str, Option<TaskResult>)]| {
            let state: Vec<(String, Option<TaskResult>)> =
                state.iter().map(|(n, r)| (n.to_string(), *r)).collect();
            move |name: &str| {
                state
                    .iter()
                    .find(|(n, _)| n == name)
                    .map(|(_, r)| TaskView {
                        result: *r,
                        items: None,
                    })
            }
        };
        let running = view(&[
            ("a", Some(TaskResult::Succeeded)),
            ("b", None),
            ("c", Some(TaskResult::Failed)),
        ]);
        assert_eq!(eval_depends(&expr, &running), None);
        let done = view(&[
            ("a", Some(TaskResult::Succeeded)),
            ("b", Some(TaskResult::Succeeded)),
            ("c", Some(TaskResult::Failed)),
        ]);
        assert_eq!(eval_depends(&expr, &done), Some(true));
    }

    #[test]
    fn rejects_malformed_expressions() {
        for bad in ["", "a &&", "(a", "a)", "'open", "a & b", "{{x"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        let deep = format!("{}a{}", "(".repeat(40), ")".repeat(40));
        assert!(parse(&deep).is_err());
    }
}
