mod initials;

#[test]
fn collapse_whitespace() {
    assert_eq!(initials::badge("  Ada  Lovelace\t Byron\n"), "ALB");
}

#[test]
fn unicode_uppercase() {
    assert_eq!(initials::badge("étoile βήτα ßeta"), "ÉΒSS");
}

#[test]
fn no_words() {
    assert_eq!(initials::badge("\n  \t"), "");
}
