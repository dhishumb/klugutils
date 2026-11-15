use super::*;

/// `(kind, qualname, start, end)` of every symbol `path`'s text holds.
fn table(path: &str, text: &str) -> Vec<(SymbolKind, String, u32, u32)> {
    let lang = lang_of(Path::new(path)).expect("a known language");
    scan("/r", path, text, lang)
        .into_iter()
        .map(|s| (s.kind, s.qualname, s.start, s.end))
        .collect()
}

fn find<'a>(syms: &'a [Symbol], qual: &str) -> &'a Symbol {
    syms.iter()
        .find(|s| s.qualname == qual)
        .unwrap_or_else(|| panic!("no {qual} in {syms:#?}"))
}

use SymbolKind as K;

#[test]
fn languages_by_extension_and_name() {
    for (p, l) in [
        ("a.py", Lang::Python),
        ("a.ts", Lang::TypeScript),
        ("a.tsx", Lang::TypeScript),
        ("a.mjs", Lang::TypeScript),
        ("a.cjs", Lang::TypeScript),
        ("a.jsx", Lang::TypeScript),
        ("src/a.rs", Lang::Rust),
        ("a.go", Lang::Go),
        ("a.groovy", Lang::Groovy),
        ("ci/Jenkinsfile", Lang::Groovy),
        ("a.zsh", Lang::Shell),
        ("a.bash", Lang::Shell),
        ("a.sh", Lang::Shell),
        ("schema.SQL", Lang::Sql),
    ] {
        assert_eq!(lang_of(Path::new(p)), Some(l), "{p}");
    }
    assert_eq!(lang_of(Path::new("README.md")), None);
    assert_eq!(lang_of(Path::new("Makefile")), None);
}

const PY: &str = r#"import os

MAX_USERS = 100
DEFAULT_NAME: str = "x"


class UserRepo(Base):
    """Users, by id."""

    table = "users"

    def __init__(self, db):
        self.db = db

    # Looks one up.
    @cached
    def find(self, user_id: int) -> "User":
        def inner():
            return 1
        return self.db.get(user_id)

    async def save(
        self,
        user,
    ):
        await self.db.put(user)


def load_user(user_id):
    return UserRepo(None).find(user_id)
"#;

#[test]
fn python_classes_methods_and_module_constants() {
    let t = table("repo.py", PY);
    assert_eq!(
        t,
        vec![
            (K::Const, "MAX_USERS".into(), 3, 3),
            (K::Const, "DEFAULT_NAME".into(), 4, 4),
            (K::Class, "UserRepo".into(), 7, 26),
            (K::Method, "UserRepo.__init__".into(), 12, 13),
            (K::Method, "UserRepo.find".into(), 15, 20),
            (K::Method, "UserRepo.save".into(), 22, 26),
            (K::Function, "load_user".into(), 29, 30),
        ]
    );
    let syms = scan("/r", "repo.py", PY, Lang::Python);
    let class = find(&syms, "UserRepo");
    assert_eq!(class.doc, "Users, by id.");
    assert_eq!(class.signature, "class UserRepo(Base)");
    let find_ = find(&syms, "UserRepo.find");
    assert_eq!(find_.doc, "Looks one up.");
    assert_eq!(find_.name, "find");
    assert_eq!(find_.depth, 2);
    assert_eq!(find_.signature, "def find(self, user_id: int) -> \"User\"");
    // The multi-line signature, collapsed.
    assert_eq!(
        find(&syms, "UserRepo.save").signature,
        "async def save( self, user, )"
    );
    assert_eq!(find(&syms, "MAX_USERS").signature, "MAX_USERS");
    // A nested function is not a symbol.
    assert!(syms.iter().all(|s| s.name != "inner"));
}

const TS: &str = r#"import { db } from "./db";

/** Fetches a user. */
export async function fetchUser(id: string): Promise<User> {
  return db.get(`user/${id}`);
}

export const toName = async (u: User): Promise<string> => {
  return u.name;
};

export const double = (n: number) => n * 2;

export interface User {
  id: string;
  name: string;
}

export type Id = string | number;

export enum Role {
  Admin,
  User,
}

export class UserService {
  private cache = new Map();

  constructor(private readonly repo: Repo) {}

  async load(id: string) {
    if (this.cache.has(id)) {
      return this.cache.get(id);
    }
    return this.repo.find(id);
  }

  static create(): UserService {
    return new UserService(new Repo());
  }

  get size(): number {
    return this.cache.size;
  }

  handle = async (e: Event) => {
    console.log(e);
  };
}

module.exports.helper = function (x) {
  return x;
};
"#;

#[test]
fn typescript_arrow_exports_and_a_class_with_async_static_and_getters() {
    let t = table("svc.ts", TS);
    assert_eq!(
        t,
        vec![
            (K::Function, "fetchUser".into(), 3, 6),
            (K::Function, "toName".into(), 8, 10),
            (K::Function, "double".into(), 12, 12),
            (K::Interface, "User".into(), 14, 17),
            (K::Type, "Id".into(), 19, 19),
            (K::Enum, "Role".into(), 21, 24),
            (K::Class, "UserService".into(), 26, 49),
            (K::Method, "UserService.constructor".into(), 29, 29),
            (K::Method, "UserService.load".into(), 31, 36),
            (K::Method, "UserService.create".into(), 38, 40),
            (K::Method, "UserService.size".into(), 42, 44),
            (K::Method, "UserService.handle".into(), 46, 48),
            (K::Function, "helper".into(), 51, 53),
        ]
    );
    let syms = scan("/r", "svc.ts", TS, Lang::TypeScript);
    let f = find(&syms, "fetchUser");
    assert_eq!(f.doc, "Fetches a user.");
    assert_eq!(
        f.signature,
        "export async function fetchUser(id: string): Promise<User>"
    );
    assert_eq!(find(&syms, "Id").signature, "export type Id");
    assert_eq!(
        find(&syms, "toName").signature,
        "export const toName = async (u: User): Promise<string> =>"
    );
}

const RS: &str = r#"use std::fmt;

/// A user.
#[derive(Debug)]
pub struct User {
    pub id: u32,
}

pub(crate) async fn load(id: u32) -> User {
    User { id }
}

impl fmt::Display for User {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.id)
    }
}

impl<T: Clone> Repo<T> {
    /// Makes one.
    pub fn new() -> Self {
        Self { items: vec!['{'] }
    }

    pub const LIMIT: usize = 10;
}

pub trait Store {
    fn get(&self, id: u32) -> Option<User>;
}

const MAX: [u8; 2] = [1, 2];

type Map = std::collections::HashMap<u32, User>;

#[cfg(test)]
mod tests {
    use super::*;

    fn helper<'a>(s: &'a str) -> &'a str {
        s
    }
}

macro_rules! user {
    ($id:expr) => {
        User { id: $id }
    };
}
"#;

#[test]
fn rust_impl_for_methods_and_pub_crate_async_fn() {
    let t = table("src/user.rs", RS);
    assert_eq!(
        t,
        vec![
            (K::Struct, "User".into(), 3, 7),
            (K::Function, "load".into(), 9, 11),
            (K::Impl, "impl Display for User".into(), 13, 17),
            (K::Method, "User.fmt".into(), 14, 16),
            (K::Impl, "impl Repo".into(), 19, 26),
            (K::Method, "Repo.new".into(), 20, 23),
            (K::Const, "Repo.LIMIT".into(), 25, 25),
            (K::Trait, "Store".into(), 28, 30),
            (K::Method, "Store.get".into(), 29, 29),
            (K::Const, "MAX".into(), 32, 32),
            (K::Type, "Map".into(), 34, 34),
            (K::Module, "tests".into(), 36, 43),
            (K::Function, "tests.helper".into(), 40, 42),
            (K::Other, "user".into(), 45, 49),
        ]
    );
    let syms = scan("/r", "src/user.rs", RS, Lang::Rust);
    let user = find(&syms, "User");
    assert_eq!(user.doc, "A user.");
    assert_eq!(user.signature, "pub struct User");
    assert_eq!(
        find(&syms, "load").signature,
        "pub(crate) async fn load(id: u32) -> User"
    );
    assert_eq!(find(&syms, "impl Display for User").name, "User");
    assert_eq!(find(&syms, "Repo.new").doc, "Makes one.");
    assert_eq!(find(&syms, "MAX").signature, "const MAX: [u8; 2]");
}

const GO: &str = r#"package users

// Repo holds users.
type Repo struct {
	db *DB
}

type ID string

type Finder interface {
	Find(id ID) (*User, error)
}

// Find looks one up.
func (r *Repo) Find(id ID) (*User, error) {
	return r.db.get(id)
}

func New(db *DB) *Repo {
	return &Repo{db: db}
}
"#;

#[test]
fn go_types_functions_and_methods() {
    assert_eq!(
        table("users.go", GO),
        vec![
            (K::Struct, "Repo".into(), 3, 6),
            (K::Type, "ID".into(), 8, 8),
            (K::Interface, "Finder".into(), 10, 12),
            (K::Method, "Repo.Find".into(), 14, 17),
            (K::Function, "New".into(), 19, 21),
        ]
    );
    let syms = scan("/r", "users.go", GO, Lang::Go);
    let f = find(&syms, "Repo.Find");
    assert_eq!(f.name, "Find");
    assert_eq!(f.doc, "Find looks one up.");
    assert_eq!(f.signature, "func (r *Repo) Find(id ID) (*User, error)");
}

const JENKINS: &str = r#"def notify(String msg) {
    echo msg
}

pipeline {
    agent any
    stages {
        stage('Build') {
            steps {
                sh 'make'
            }
        }
        stage("Test") {
            parallel {
                stage('Unit') {
                    steps { sh 'make test' }
                }
                stage('Lint') {
                    steps { sh 'make lint' }
                }
            }
        }
    }
}
"#;

#[test]
fn jenkinsfile_stages_nest_one_level() {
    assert_eq!(
        table("Jenkinsfile", JENKINS),
        vec![
            (K::Function, "notify".into(), 1, 3),
            (K::Stage, "Build".into(), 8, 12),
            (K::Stage, "Test".into(), 13, 22),
            (K::Stage, "Test.Unit".into(), 15, 17),
            (K::Stage, "Test.Lint".into(), 18, 20),
        ]
    );
    let syms = scan("/r", "Jenkinsfile", JENKINS, Lang::Groovy);
    assert_eq!(find(&syms, "Build").signature, "stage('Build')");
}

const SH: &str = r#"#!/bin/sh
set -e

# Builds it.
build() {
    if [ -n "$1" ]; then
        echo "{"
    fi
}

function deploy {
    build
}

quick() { echo hi; }
"#;

#[test]
fn shell_functions_end_at_their_closing_brace() {
    assert_eq!(
        table("ci.sh", SH),
        vec![
            (K::Function, "build".into(), 4, 9),
            (K::Function, "deploy".into(), 11, 13),
            (K::Function, "quick".into(), 15, 15),
        ]
    );
    let syms = scan("/r", "ci.sh", SH, Lang::Shell);
    assert_eq!(find(&syms, "build").doc, "Builds it.");
    assert_eq!(find(&syms, "build").signature, "build()");
}

const SQL: &str = r#"-- Users.
CREATE TABLE IF NOT EXISTS public.users (
    id INTEGER PRIMARY KEY,
    name TEXT -- the name; shown
);

create or replace view active_users as
  select * from users where name <> ';';

CREATE INDEX users_name ON users(name);
"#;

#[test]
fn sql_statements_end_at_the_semicolon() {
    assert_eq!(
        table("schema.sql", SQL),
        vec![
            (K::Table, "public.users".into(), 1, 5),
            (K::Table, "active_users".into(), 7, 8),
            (K::Other, "users_name".into(), 10, 10),
        ]
    );
    let syms = scan("/r", "schema.sql", SQL, Lang::Sql);
    let u = find(&syms, "public.users");
    assert_eq!(u.name, "users");
    assert_eq!(u.doc, "Users.");
    assert_eq!(u.signature, "CREATE TABLE IF NOT EXISTS public.users");
}

/// An unbalanced brace (here, in a regex literal the masker cannot
/// read) does not swallow the next declaration: `end` stops before it.
#[test]
fn end_stops_at_the_next_declaration() {
    let ts =
        "function a() {\n  const re = /{/;\n  return 1;\n}\n\nfunction b() {\n  return 2;\n}\n";
    assert_eq!(
        table("x.ts", ts),
        vec![
            (K::Function, "a".into(), 1, 4),
            (K::Function, "b".into(), 6, 8),
        ]
    );
    // Python: a method ends where the next one starts.
    let py = "class A:\n    def f(self):\n        pass\n    def g(self):\n        pass\n";
    assert_eq!(
        table("a.py", py),
        vec![
            (K::Class, "A".into(), 1, 5),
            (K::Method, "A.f".into(), 2, 3),
            (K::Method, "A.g".into(), 4, 5),
        ]
    );
}

#[test]
fn symbols_serialize_with_lowercase_kinds() {
    let syms = scan("/r", "a.py", "def f():\n    pass\n", Lang::Python);
    let v = serde_json::to_value(&syms[0]).unwrap();
    assert_eq!(v["kind"], "function");
    assert_eq!(v["start"], 1);
    let back: Symbol = serde_json::from_value(v).unwrap();
    assert_eq!(back, syms[0]);
}
