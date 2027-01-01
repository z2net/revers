struct Item {
    struct Item *next;
    int value;
};

static struct Item item = {0, 27};

__declspec(noinline) int measure_item(struct Item *entry) {
    return entry->value;
}

int main(void) {
    return measure_item(&item) + 11;
}
