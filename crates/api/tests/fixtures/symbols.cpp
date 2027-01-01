struct Node {
    Node *next;
    int number;
};

static Node root = {nullptr, 7};
Node *anchor = &root;
extern int optional_hook() __attribute__((weak));

__attribute__((noinline, aligned(64))) int measure(Node *node) {
    static int shared = 2;
    return node->number + shared;
}

__attribute__((noinline, aligned(64))) int measure_counter(Node *node) {
    static int shared = 5;
    return node->number + shared;
}

int main() {
    if (optional_hook)
        return optional_hook();
    return measure(anchor) + measure_counter(anchor);
}
