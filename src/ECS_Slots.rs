
pub struct Slots<T> {
    items: Vec<Option<T>>,
    generations: Vec<u32>,
    free_indices: Vec<u32>,
}

impl<T> Slots<T> {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            generations: Vec::new(),
            free_indices: Vec::new(),
        }
    }

    pub fn allocate(&mut self) -> (u32, u32) {
        if let Some(index) = self.free_indices.pop() {
            (index, self.generations[index as usize])
        } else {
            let index = self.generations.len() as u32;
            self.generations.push(0);
            (index, 0)
        }
    }

    pub fn insert(&mut self, index: u32, value: T) {
        let idx = index as usize;
        if idx < self.items.len() {
            self.items[idx] = Some(value);
        } else {
            self.items.push(Some(value));
        }
    }

    pub fn get(&self, index: u32, generation: u32) -> Option<&T> {
        let idx = index as usize;
        if idx >= self.generations.len() || self.generations[idx] != generation {
            return None;
        }
        self.items[idx].as_ref()
    }

    pub fn free(&mut self, index: u32, generation: u32) -> Option<T> {
        let idx = index as usize; 

        if idx < self.generations.len() && self.generations[idx] == generation {
            self.generations[idx] += 1;
            self.free_indices.push(idx as u32);
            self.items[idx].take()
        } else {
            None
        }
    }
}