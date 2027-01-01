int main(void) {
    volatile unsigned int counters[2] = {42, 42};
    volatile unsigned int *volatile values = counters;
    volatile unsigned int previous = values[0];
    values[0] = previous + 1;
    return values[0] == 43 && values[1] == 42 ? 0 : 1;
}
