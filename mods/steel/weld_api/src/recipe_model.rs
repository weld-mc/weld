//! Recipes of a mod's own kind (design: docs/design/step9l.md §7): the same file for woven mods and packages (`weld-mod` includes it).

/// What a recipe makes.
#[derive(Debug, Clone, PartialEq)]
pub struct RecipeResult {
    pub item: String,
    pub count: i32,
    /// How often it comes, 0 to 1.
    pub chance: f32,
}

/// A recipe of a mod's own kind (`reg.recipe_kind(..)`) that fits what's in some slots: `ctx.recipe(polishing, &["input"])`. Make it with
/// `ctx.craft(&recipe, "output")`.
#[derive(Debug, Clone, PartialEq)]
pub struct KindRecipe {
    pub(crate) id: String,
    /// The slots it was found for.
    pub(crate) slots: Vec<String>,
    pub(crate) numbers: Vec<(String, i32)>,
    pub(crate) results: Vec<RecipeResult>,
    pub(crate) experience: f32,
    pub(crate) container: Option<String>,
}

impl KindRecipe {
    /// Its name, as "gems:polished_ruby" for `data/gems/recipe/polished_ruby.json`.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// One of the kind's numbers: the file's, or the kind's usual one. 0 for a number the kind doesn't have.
    #[must_use]
    pub fn number(&self, name: &str) -> i32 {
        self.numbers.iter().find(|(n, _)| n == name).map_or(0, |(_, v)| *v)
    }

    #[must_use]
    pub fn results(&self) -> &[RecipeResult] {
        &self.results
    }

    /// The experience its file gives, for the mod to hand out; 0 when it says nothing.
    #[must_use]
    pub fn experience(&self) -> f32 {
        self.experience
    }

    /// The item its result goes in (a bowl), if its file names one. `craft` doesn't take it: the mod says when.
    #[must_use]
    pub fn container(&self) -> Option<&str> {
        self.container.as_deref()
    }
}

/// A kind being made, as both forms' builders collect it.
#[derive(Debug, Clone, PartialEq)]
pub struct KindSpec {
    pub(crate) name: String,
    pub(crate) inputs: (u32, u32),
    pub(crate) results: (u32, u32),
    pub(crate) numbers: Vec<(String, i32)>,
    pub(crate) in_order: bool,
}

impl KindSpec {
    pub(crate) fn new(name: &str) -> Self {
        Self { name: name.to_owned(), inputs: (1, 9), results: (1, 1), numbers: Vec::new(), in_order: false }
    }
}

/// The builder's calls, the same in both forms: each fills `self.spec`.
macro_rules! recipe_kind_methods {
    () => {
        /// How many ingredients a recipe has; 1 to 9 unless said, 27 at most.
        pub fn inputs(mut self, how_many: std::ops::RangeInclusive<u32>) -> Self {
            self.spec.inputs = (*how_many.start(), *how_many.end());
            self
        }
        /// How many results; one unless said, 9 at most.
        pub fn results(mut self, how_many: std::ops::RangeInclusive<u32>) -> Self {
            self.spec.results = (*how_many.start(), *how_many.end());
            self
        }
        /// A number each recipe has, and what it is where a file doesn't say: `.number("time", 100)`. Read it with `recipe.number("time")`.
        pub fn number(mut self, name: &str, usual: i32) -> Self {
            self.spec.numbers.push((name.to_owned(), usual));
            self
        }
        /// The first ingredient goes in the first slot asked about, and so on. Otherwise they go anywhere, as in a shapeless recipe.
        pub fn in_order(mut self) -> Self {
            self.spec.in_order = true;
            self
        }
    };
}
pub(crate) use recipe_kind_methods;
