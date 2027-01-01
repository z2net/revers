fn main() {
    let value = std::hint::black_box(37);
    std::process::exit(value);
}
