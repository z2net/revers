int main(void) {
    volatile unsigned char payload[] = {0x8a, 0x14, 0x00, 0x72, 0xff, 0x31, 0x9c};
    volatile unsigned char *volatile bytes = payload;
    return bytes[0] == 0x8a ? 0 : 1;
}
