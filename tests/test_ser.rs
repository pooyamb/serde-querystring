#![cfg(feature = "serde")]

use std::{collections::BTreeMap, fmt::Debug};

use _serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_querystring::{from_str, to_string, ErrorKind, ParseMode, ParseMode::*};

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(crate = "_serde")]
struct Field<T> {
    value: T,
}

fn round_trip<T: Debug + DeserializeOwned + PartialEq + Serialize>(
    input: T,
    mode: ParseMode,
    expected: &str,
) {
    let query = to_string(&input, mode).unwrap();
    assert_eq!(query, expected);
    assert_eq!(from_str::<T>(&query, mode).unwrap(), input);
}

#[test]
fn scalars_and_escaping() {
    #[derive(Debug, Deserialize, PartialEq, Serialize)]
    #[serde(crate = "_serde")]
    struct Search {
        #[serde(rename = "a&b")]
        query: String,
        page: u32,
        optional: Option<String>,
        exact: bool,
        ratio: f64,
    }

    for mode in [UrlEncoded, Duplicate, Delimiter(b'|'), Brackets] {
        round_trip(
            Search {
                query: "a+b = 雪%#?".to_owned(),
                page: 2,
                optional: None,
                exact: false,
                ratio: -0.25,
            },
            mode,
            "a%26b=a%2Bb+%3D+%E9%9B%AA%25%23%3F&page=2&exact=false&ratio=-0.25",
        );
        round_trip(
            Field {
                value: Some(String::new()),
            },
            mode,
            "value=",
        );
        round_trip(Field { value: '☺' }, mode, "value=%E2%98%BA");
        round_trip(
            Field {
                value: serde_bytes::ByteBuf::from(vec![0, 255, b'&']),
            },
            mode,
            "value=%00%FF%26",
        );
    }
}

#[test]
fn wide_integers_and_form_punctuation() {
    for mode in [UrlEncoded, Duplicate, Delimiter(b','), Brackets] {
        round_trip(
            Field { value: i128::MIN },
            mode,
            &format!("value={}", i128::MIN),
        );
        round_trip(
            Field { value: u128::MAX },
            mode,
            &format!("value={}", u128::MAX),
        );
        round_trip(
            Field {
                value: "*-._~".to_owned(),
            },
            mode,
            "value=*-._%7E",
        );
    }
}

#[test]
fn newtypes_and_tuple_structs() {
    #[derive(Debug, Deserialize, PartialEq, Serialize)]
    #[serde(crate = "_serde")]
    struct Id(i128);
    #[derive(Debug, Deserialize, PartialEq, Serialize)]
    #[serde(crate = "_serde")]
    struct Pair(Id, u128);

    round_trip(Field { value: Id(-42) }, UrlEncoded, "value=-42");
    round_trip(
        Field {
            value: Pair(Id(-1), 2),
        },
        Duplicate,
        "value=-1&value=2",
    );
}

#[test]
fn sequences_use_the_requested_mode() {
    for (mode, expected) in [
        (Duplicate, "value=x%7Cy&value=z"),
        (Delimiter(b'|'), "value=x%7Cy|z"),
        (Brackets, "value[0]=x%7Cy&value[1]=z"),
    ] {
        round_trip(
            Field {
                value: vec!["x|y".to_owned(), "z".to_owned()],
            },
            mode,
            expected,
        );
    }
    round_trip(
        Field {
            value: (true, -12, 5),
        },
        Delimiter(b','),
        "value=true,-12,5",
    );
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(crate = "_serde")]
enum Filter {
    All,
    #[serde(rename = "at least")]
    Minimum(u32),
    Range(i32, i32),
    Match {
        text: String,
        exact: bool,
    },
}

#[test]
fn bracket_paths_are_scoped_to_one_field() {
    #[derive(Debug, Deserialize, PartialEq, Serialize)]
    #[serde(crate = "_serde")]
    struct Query {
        filters: BTreeMap<String, Filter>,
        page: usize,
    }
    let mut filters = BTreeMap::new();
    filters.insert("a b".to_owned(), Filter::Range(-3, 5));
    filters.insert(
        "c".to_owned(),
        Filter::Match {
            text: "x=y".to_owned(),
            exact: true,
        },
    );
    round_trip(
        Query { filters, page: 2 },
        Brackets,
        "filters[a+b][Range][0]=-3&filters[a+b][Range][1]=5&filters[c][Match][text]=x%3Dy&filters[c][Match][exact]=true&page=2",
    );
    round_trip(
        Field {
            value: Filter::Minimum(7),
        },
        Brackets,
        "value[at+least]=7",
    );
    round_trip(Field { value: Filter::All }, UrlEncoded, "value=All");
}

#[test]
fn incompatible_shapes_are_errors() {
    #[derive(Serialize)]
    #[serde(crate = "_serde")]
    struct Unit;

    fn reject<T: Serialize>(value: T, mode: ParseMode) {
        assert!(to_string(&Field { value }, mode).is_err());
    }

    assert_eq!(
        to_string(&5, Brackets).unwrap_err().kind,
        ErrorKind::InvalidType
    );
    reject(Unit, Brackets);
    reject((), UrlEncoded);
    reject(vec![1], UrlEncoded);
    reject(Field { value: true }, Duplicate);
    reject(Filter::Minimum(1), Duplicate);
    reject(vec![vec![0]], Brackets);
    reject(Vec::<u8>::new(), Duplicate);
    reject(Vec::<u8>::new(), Brackets);
    reject(vec!["a", ""], Delimiter(b'|'));
    reject(vec![1, 2], Delimiter(b'&'));
    reject(vec![-1, 2], Delimiter(b'-'));
    assert!(to_string(&BTreeMap::from([("", 1)]), Duplicate).is_err());
    assert!(to_string(&BTreeMap::from([((1, 2), 3)]), Brackets).is_err());
    assert!(to_string(&BTreeMap::from([("x[y]", 1)]), Brackets).is_err());
}

#[test]
fn empty_bracket_payloads_preserve_the_key() {
    #[derive(Debug, Deserialize, PartialEq, Serialize)]
    #[serde(crate = "_serde")]
    enum Action {
        Change(Option<u32>),
    }

    round_trip(
        Field {
            value: Action::Change(None),
        },
        Brackets,
        "value[Change]",
    );
    round_trip(
        Field {
            value: BTreeMap::<String, u32>::new(),
        },
        Brackets,
        "value=",
    );
}

#[test]
fn invalid_fields_report_the_key_and_preserve_the_error() {
    struct Invalid;

    impl Serialize for Invalid {
        fn serialize<S: _serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
            Err(_serde::ser::Error::custom("value out of range"))
        }
    }

    let input = Field {
        value: BTreeMap::from([("user id", Invalid)]),
    };
    let err = to_string(&input, Brackets).unwrap_err();
    assert_eq!(err.value, "value[user+id]");
    assert_eq!(err.message, "value out of range");
    assert_eq!(err.kind, ErrorKind::Other);

    let err = to_string(
        &Field {
            value: vec![Some(1), None],
        },
        Duplicate,
    )
    .unwrap_err();
    assert_eq!(err.value, "value");
    assert_eq!(err.kind, ErrorKind::InvalidType);
}

#[test]
fn delimiter_must_be_unambiguous_before_decoding() {
    round_trip(
        Field {
            value: vec!["x y".to_owned(), "a+b".to_owned()],
        },
        Delimiter(b'+'),
        "value=x%20y+a%2Bb",
    );
    round_trip(
        Field {
            value: vec!["a_b".to_owned(), "雪".to_owned()],
        },
        Delimiter(b'_'),
        "value=a%5Fb_%E9%9B%AA",
    );
    round_trip(
        Field {
            value: Vec::<String>::new(),
        },
        Delimiter(b','),
        "value=",
    );
    for delimiter in [b'&', b'%', b'#', 0, 255, b'2'] {
        let err = to_string(
            &Field {
                value: vec!["a+b", "b"],
            },
            Delimiter(delimiter),
        )
        .unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidEncoding);
    }
}
