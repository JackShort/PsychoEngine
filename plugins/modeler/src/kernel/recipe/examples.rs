//! The recipes that ship as examples. This is the only list of them: the guide,
//! the tests and the documentation all read it.

pub struct Example {
    pub name: &'static str,
    pub source: &'static str,
}
impl Example {
    /// The first sentence of the comment a recipe opens with.
    pub fn about(&self) -> String {
        let lines = self.source.lines().map_while(|l| l.strip_prefix("//"));
        let text = lines.map(str::trim).collect::<Vec<_>>().join(" ");
        text.find(". ").map_or(text.as_str(), |end| &text[..=end]).to_owned()
    }
}
macro_rules! examples {
    ($($name:literal),* $(,)?) => {
        &[$(Example { name: $name, source: include_str!(concat!("../../../recipes/", $name, ".psy")) }),*]
    };
}
/// Every `.psy` file in `recipes/`, small ones first.
pub const EXAMPLES: &[Example] = examples![
    "crate", "barrel", "tree", "lantern", "lamp", "cart", "chest", "ranger", "guinea_pig", "duck", "turret", "sword", "desk", "rifle", "pickup", "guard", "cottage",
];

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_recipe_in_the_folder_is_listed_and_says_what_it_is() {
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("recipes");
        let mut files: Vec<String> = std::fs::read_dir(folder)
            .unwrap()
            .filter_map(|f| f.unwrap().file_name().into_string().unwrap().strip_suffix(".psy").map(str::to_owned))
            .collect();
        let mut names: Vec<&str> = EXAMPLES.iter().map(|e| e.name).collect();
        files.sort();
        names.sort_unstable();
        assert_eq!(files, names, "list each recipe in EXAMPLES once");
        for e in EXAMPLES {
            let about = e.about();
            assert!((12..160).contains(&about.len()) && about.ends_with('.'), "{}: {about:?}", e.name);
        }
    }
}
