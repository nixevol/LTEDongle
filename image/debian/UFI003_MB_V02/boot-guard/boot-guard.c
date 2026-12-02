#include <ctype.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#ifndef SELFTEST
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <sys/stat.h>
#include <sys/sysmacros.h>
#include <unistd.h>
#endif

/* 与面板、刷机工具同一套校验。当前是测试版：结果写入记录，不拦截启动。 */

static uint32_t rotr(uint32_t x, uint32_t n) {
    return (x >> n) | (x << (32 - n));
}

static const uint32_t K[64] = {
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2
};

static void sha256_block(uint32_t state[8], const uint8_t block[64]) {
    uint32_t w[64];
    for (int i = 0; i < 16; i++) {
        w[i] = ((uint32_t)block[i * 4] << 24) | ((uint32_t)block[i * 4 + 1] << 16) |
               ((uint32_t)block[i * 4 + 2] << 8) | (uint32_t)block[i * 4 + 3];
    }
    for (int i = 16; i < 64; i++) {
        uint32_t s0 = rotr(w[i - 15], 7) ^ rotr(w[i - 15], 18) ^ (w[i - 15] >> 3);
        uint32_t s1 = rotr(w[i - 2], 17) ^ rotr(w[i - 2], 19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16] + s0 + w[i - 7] + s1;
    }
    uint32_t a = state[0], b = state[1], c = state[2], d = state[3];
    uint32_t e = state[4], f = state[5], g = state[6], h = state[7];
    for (int i = 0; i < 64; i++) {
        uint32_t S1 = rotr(e, 6) ^ rotr(e, 11) ^ rotr(e, 25);
        uint32_t ch = (e & f) ^ ((~e) & g);
        uint32_t t1 = h + S1 + ch + K[i] + w[i];
        uint32_t S0 = rotr(a, 2) ^ rotr(a, 13) ^ rotr(a, 22);
        uint32_t maj = (a & b) ^ (a & c) ^ (b & c);
        uint32_t t2 = S0 + maj;
        h = g;
        g = f;
        f = e;
        e = d + t1;
        d = c;
        c = b;
        b = a;
        a = t1 + t2;
    }
    state[0] += a;
    state[1] += b;
    state[2] += c;
    state[3] += d;
    state[4] += e;
    state[5] += f;
    state[6] += g;
    state[7] += h;
}

static void sha256(const uint8_t *msg, size_t len, uint8_t out[32]) {
    uint32_t state[8] = {0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
                         0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19};
    uint8_t block[64];
    size_t offset = 0;
    while (len - offset >= 64) {
        sha256_block(state, msg + offset);
        offset += 64;
    }
    size_t rest = len - offset;
    memset(block, 0, sizeof(block));
    memcpy(block, msg + offset, rest);
    block[rest] = 0x80;
    if (rest >= 56) {
        sha256_block(state, block);
        memset(block, 0, sizeof(block));
    }
    uint64_t bits = (uint64_t)len * 8;
    for (int i = 0; i < 8; i++) {
        block[63 - i] = (uint8_t)(bits >> (8 * i));
    }
    sha256_block(state, block);
    for (int i = 0; i < 8; i++) {
        out[i * 4] = (uint8_t)(state[i] >> 24);
        out[i * 4 + 1] = (uint8_t)(state[i] >> 16);
        out[i * 4 + 2] = (uint8_t)(state[i] >> 8);
        out[i * 4 + 3] = (uint8_t)state[i];
    }
}

static void hmac_sha256(const uint8_t *key, size_t key_len, const uint8_t *msg, size_t msg_len, uint8_t out[32]) {
    uint8_t key_block[64];
    memset(key_block, 0, sizeof(key_block));
    if (key_len > 64) {
        sha256(key, key_len, key_block);
    } else {
        memcpy(key_block, key, key_len);
    }
    uint8_t ipad[64], opad[64];
    for (int i = 0; i < 64; i++) {
        ipad[i] = key_block[i] ^ 0x36;
        opad[i] = key_block[i] ^ 0x5c;
    }
    uint8_t *inner = malloc(64 + msg_len);
    if (!inner) {
        return;
    }
    memcpy(inner, ipad, 64);
    memcpy(inner + 64, msg, msg_len);
    uint8_t inner_hash[32];
    sha256(inner, 64 + msg_len, inner_hash);
    free(inner);
    uint8_t outer[96];
    memcpy(outer, opad, 64);
    memcpy(outer + 64, inner_hash, 32);
    sha256(outer, 96, out);
}

static void pepper(uint8_t *out, size_t *out_len) {
    static const uint8_t parts[][4] = {
        {0xc7, 0x93, 0xc3, 0x94},
        {0xc6, 0x91, 0xc0, 0x97},
        {0x9d, 0xc4, 0x95, 0xc1},
        {0x91, 0x92, 0xc6, 0x96},
        {0xc8, 0xcc, 0xc3, 0xcc},
        {0xd5, 0xc4, 0xcb, 0xc0},
    };
    size_t n = 0;
    for (size_t i = 0; i < sizeof(parts) / sizeof(parts[0]); i++) {
        for (size_t j = 0; j < 4; j++) {
            out[n++] = parts[i][j] ^ 0xA5;
        }
    }
    out[n++] = 0xc9 ^ 0xA5;
    *out_len = n;
}

static void tag(const char *serial, const char *chip, char hex[65]) {
    uint8_t key[32];
    size_t key_len = 0;
    pepper(key, &key_len);
    size_t serial_len = strlen(serial);
    size_t chip_len = strlen(chip);
    size_t msg_len = serial_len + 1 + chip_len;
    uint8_t *msg = malloc(msg_len);
    if (!msg) {
        hex[0] = 0;
        return;
    }
    memcpy(msg, serial, serial_len);
    msg[serial_len] = '\n';
    memcpy(msg + serial_len + 1, chip, chip_len);
    uint8_t mac[32];
    hmac_sha256(key, key_len, msg, msg_len, mac);
    free(msg);
    static const char digits[] = "0123456789abcdef";
    for (int i = 0; i < 32; i++) {
        hex[i * 2] = digits[mac[i] >> 4];
        hex[i * 2 + 1] = digits[mac[i] & 0xf];
    }
    hex[64] = 0;
}

static void trim_inplace(char *text) {
    size_t len = strlen(text);
    while (len > 0 && (text[len - 1] == '\0' || isspace((unsigned char)text[len - 1]))) {
        text[--len] = 0;
    }
    size_t start = 0;
    while (text[start] && (text[start] == '\0' || isspace((unsigned char)text[start]))) {
        start++;
    }
    if (start) {
        memmove(text, text + start, strlen(text + start) + 1);
    }
}

#ifndef SELFTEST
static int read_text(const char *path, char *buf, size_t buf_len) {
    int fd = open(path, O_RDONLY);
    if (fd < 0) {
        return -1;
    }
    ssize_t n = read(fd, buf, buf_len - 1);
    close(fd);
    if (n < 0) {
        return -1;
    }
    buf[n] = 0;
    for (ssize_t i = 0; i < n; i++) {
        if (buf[i] == '\0') {
            buf[i] = 0;
            break;
        }
    }
    trim_inplace(buf);
    return 0;
}

static int field_value(const char *text, const char *name, char *out, size_t out_len) {
    size_t name_len = strlen(name);
    const char *p = text;
    while (*p) {
        const char *end = strchr(p, '\n');
        size_t len = end ? (size_t)(end - p) : strlen(p);
        if (len > name_len + 1 && strncmp(p, name, name_len) == 0 && p[name_len] == '=') {
            size_t value_len = len - name_len - 1;
            while (value_len > 0 && (p[name_len + 1 + value_len - 1] == '\r' || p[name_len + 1 + value_len - 1] == ' ')) {
                value_len--;
            }
            if (value_len == 0 || value_len >= out_len) {
                return -1;
            }
            memcpy(out, p + name_len + 1, value_len);
            out[value_len] = 0;
            return 0;
        }
        if (!end) {
            break;
        }
        p = end + 1;
    }
    return -1;
}

static int open_devinfo(void) {
    DIR *dir = opendir("/sys/class/block");
    if (!dir) {
        return -1;
    }
    int fd = -1;
    struct dirent *entry;
    while ((entry = readdir(dir)) != NULL) {
        if (entry->d_name[0] == '.') {
            continue;
        }
        char uevent[256];
        snprintf(uevent, sizeof(uevent), "/sys/class/block/%s/uevent", entry->d_name);
        char text[1024];
        if (read_text(uevent, text, sizeof(text)) != 0) {
            continue;
        }
        char part[64];
        if (field_value(text, "PARTNAME", part, sizeof(part)) != 0 || strcmp(part, "devinfo") != 0) {
            continue;
        }
        char node[128];
        snprintf(node, sizeof(node), "/dev/%s", entry->d_name);
        fd = open(node, O_RDONLY);
        if (fd < 0) {
            char devtxt[64];
            char devpath[256];
            snprintf(devpath, sizeof(devpath), "/sys/class/block/%s/dev", entry->d_name);
            if (read_text(devpath, devtxt, sizeof(devtxt)) == 0) {
                unsigned major = 0, minor = 0;
                if (sscanf(devtxt, "%u:%u", &major, &minor) == 2) {
                    mknod(node, S_IFBLK | 0600, makedev(major, minor));
                    fd = open(node, O_RDONLY);
                }
            }
        }
        if (fd >= 0) {
            char size_path[256];
            char size_text[64];
            snprintf(size_path, sizeof(size_path), "/sys/class/block/%s/size", entry->d_name);
            if (read_text(size_path, size_text, sizeof(size_text)) == 0) {
                unsigned long long sectors = strtoull(size_text, NULL, 10);
                if (sectors > 0) {
                    if (lseek(fd, (off_t)(sectors - 1) * 512, SEEK_SET) < 0) {
                        close(fd);
                        fd = -1;
                    }
                }
            }
        }
        break;
    }
    closedir(dir);
    return fd;
}

#endif

#ifndef SELFTEST
static void write_record(const char *text) {
    size_t len = strlen(text);
    int kmsg = open("/dev/kmsg", O_WRONLY);
    if (kmsg >= 0) {
        write(kmsg, text, len);
        close(kmsg);
    }
    int fd = open("/run/boot-guard.log", O_WRONLY | O_CREAT | O_TRUNC, 0644);
    if (fd >= 0) {
        write(fd, text, len);
        close(fd);
    }
}
#endif

#ifdef SELFTEST
int main(int argc, char **argv) {
    if (argc != 3) {
        return 2;
    }
    char hex[65];
    tag(argv[1], argv[2], hex);
    puts(hex);
    return 0;
}
#else
int main(void) {
    alarm(3);
    char serial[128];
    char chip[80];
    char check[80];
    char hex[65];
    const char *result = "absent";
    serial[0] = 0;
    chip[0] = 0;
    check[0] = 0;
    hex[0] = 0;
    if (read_text("/proc/device-tree/serial-number", serial, sizeof(serial)) != 0) {
        serial[0] = 0;
    }
    int fd = open_devinfo();
    if (fd < 0) {
        result = "no-partition";
    } else {
        char sector[512];
        ssize_t n = read(fd, sector, sizeof(sector));
        close(fd);
        if (n <= 0) {
            result = "unreadable";
        } else {
            sector[sizeof(sector) - 1] = 0;
            for (int i = 0; i < n; i++) {
                if (sector[i] == '\0') {
                    sector[i] = 0;
                    break;
                }
            }
            field_value(sector, "chip_serial", chip, sizeof(chip));
            if (field_value(sector, "imei_check", check, sizeof(check)) != 0) {
                result = "absent";
            } else if (chip[0] == 0) {
                result = "no-chip";
            } else if (serial[0] == 0) {
                result = "no-serial";
            } else {
                tag(serial, chip, hex);
                result = strcmp(hex, check) == 0 ? "match" : "mismatch";
            }
        }
    }
    char record[640];
    snprintf(record, sizeof(record),
             "result=%s\nserial=%s\nchip=%s\nstored=%s\ncomputed=%s\n",
             result, serial, chip, check, hex);
    write_record(record);
    if (strcmp(result, "mismatch") == 0 || strcmp(result, "no-chip") == 0 || strcmp(result, "no-serial") == 0) {
        return 1;
    }
    return 0;
}
#endif
