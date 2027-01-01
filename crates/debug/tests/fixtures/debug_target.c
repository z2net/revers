int increment(int value) {
    return value + 1;
}

int main(void) {
    volatile int value = increment(40);
    return value == 41 ? 0 : 1;
}
