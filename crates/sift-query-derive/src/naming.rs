pub(crate) use sift_query_algorithm::is_ascii_name as valid_name;

pub(crate) fn to_snake_case(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    let mut output = String::with_capacity(value.len() + 4);
    for (index, &character) in chars.iter().enumerate() {
        if character.is_ascii_uppercase() {
            if index > 0 {
                let prev = chars[index - 1];
                let next_is_lower = chars.get(index + 1).is_some_and(char::is_ascii_lowercase);
                if prev != '_' && (!prev.is_ascii_uppercase() || next_is_lower) {
                    output.push('_');
                }
            }
            output.push(character.to_ascii_lowercase());
        } else {
            output.push(character);
        }
    }
    output
}

pub(crate) fn to_screaming_snake(value: &str) -> String {
    to_snake_case(value.trim_start_matches("r#")).to_ascii_uppercase()
}

#[cfg(test)]
mod tests {
    use super::{to_screaming_snake, to_snake_case, valid_name};

    #[test]
    fn snake_case_leaves_plain_lowercase_names() {
        assert_eq!(to_snake_case("name"), "name");
        assert_eq!(to_snake_case("already_snake"), "already_snake");
    }

    #[test]
    fn snake_case_inserts_underscore_before_capitals() {
        assert_eq!(to_snake_case("userName"), "user_name");
        assert_eq!(to_snake_case("UserName"), "user_name");
    }

    #[test]
    fn snake_case_groups_uppercase_acronyms() {
        assert_eq!(to_snake_case("HTTPRequest"), "http_request");
        assert_eq!(to_snake_case("UserID"), "user_id");
        assert_eq!(to_snake_case("XMLHttpRequest"), "xml_http_request");
        assert_eq!(to_snake_case("already_Snake"), "already_snake");
    }

    #[test]
    fn snake_case_keeps_non_capitals() {
        assert_eq!(to_snake_case("field2name"), "field2name");
    }

    #[test]
    fn snake_case_empty_input() {
        assert_eq!(to_snake_case(""), "");
    }

    #[test]
    fn screaming_snake_uppercases_snake_output() {
        assert_eq!(to_screaming_snake("userName"), "USER_NAME");
        assert_eq!(to_screaming_snake("name"), "NAME");
    }

    #[test]
    fn screaming_snake_strips_raw_identifier_prefix() {
        assert_eq!(to_screaming_snake("r#type"), "TYPE");
    }

    #[test]
    fn valid_name_accepts_ascii_identifier_grammar() {
        assert!(valid_name("name"));
        assert!(valid_name("Name_2"));
        assert!(valid_name("z"));
    }

    #[test]
    fn valid_name_rejects_invalid_inputs() {
        assert!(!valid_name(""));
        assert!(!valid_name("2name"));
        assert!(!valid_name("_name"));
        assert!(!valid_name("with-dash"));
        assert!(!valid_name("with space"));
        assert!(!valid_name("café"));
    }
}
