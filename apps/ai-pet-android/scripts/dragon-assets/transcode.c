#include <string.h>
// Input is a stream of equally sized RGBA frames. Premultiplied resampling
// avoids bleeding the RGB values of the transparent backdrop into the hair.
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <webp/encode.h>
#include <webp/mux.h>
#include <webp/demux.h>

#define CHECK(c) do { if (!(c)) { fprintf(stderr, "%s:%d: %s\n", __FILE__, __LINE__, #c); return 1; } } while (0)

// Decode the final animation, including disposal and blending, before saving it.
static int verify(const WebPData *data, uint32_t side, int duration) {
    WebPAnimDecoder *decoder = WebPAnimDecoderNew(data, NULL);
    CHECK(decoder);
    WebPAnimInfo info;
    CHECK(WebPAnimDecoderGetInfo(decoder, &info));
    CHECK(info.canvas_width == side && info.canvas_height == side && info.frame_count > 1);
    CHECK(info.bgcolor == 0 && info.loop_count == 0);

    uint8_t *frame = NULL;
    const size_t area = side * side;
    uint8_t *initial = malloc(area);
    CHECK(initial);
    int timestamp = 0, frames = 0;
    unsigned long long largest = 0;
    while (WebPAnimDecoderHasMoreFrames(decoder)) {
        int previous = timestamp;
        CHECK(WebPAnimDecoderGetNext(decoder, &frame, &timestamp));
        CHECK(timestamp > previous);
        size_t opaque = 0, clear = 0;
        unsigned long long change = 0;
        for (size_t i = 0; i < area; ++i) {
            uint8_t alpha = frame[4 * i + 3];
            opaque += alpha >= 245;
            clear += !alpha;
            if (i < side || i >= area - side || i % side == 0 || i % side == side - 1)
                CHECK(!alpha);
            if (frames == 0) initial[i] = alpha;
            change += abs(alpha - initial[i]);
        }
        CHECK(clear > area / 5 && opaque > area / 30);
        if (largest < change) largest = change;
        ++frames;
    }
    free(initial);
    WebPAnimDecoderDelete(decoder);
    CHECK(largest > area && timestamp == duration);
    printf("{\"frames\":%d,\"durationMs\":%d}\n", frames, timestamp);
    return 0;
}

int main(int argc, char **argv) {
    CHECK(argc == 6 || argc == 7);
    const int clean = argc == 7, lantern = clean && !strcmp(argv[6], "lantern");
    CHECK(!clean || lantern || !strcmp(argv[6], "green"));
    const int input = atoi(argv[1]), side = atoi(argv[2]);
    const int quality = atoi(argv[3]), fps = atoi(argv[4]);
    CHECK(input > 0 && input <= 640 && side > 0 && side <= 640 && fps > 0 && fps <= 60);
    WebPConfig config;
    CHECK(WebPConfigInit(&config));
    config.quality = quality;
    config.method = 4;
    config.alpha_quality = 18;
    CHECK(WebPValidateConfig(&config));
    WebPAnimEncoderOptions opts;
    CHECK(WebPAnimEncoderOptionsInit(&opts));
    opts.anim_params.bgcolor = 0;
    opts.anim_params.loop_count = 0;
    WebPAnimEncoder *enc = WebPAnimEncoderNew(side, side, &opts);
    CHECK(enc);

    int frames = 0, timestamp = 0;
    size_t bytes = input * input * 4;
    uint8_t *buf = malloc(bytes);
    CHECK(buf);
    size_t count;
    while ((count = fread(buf, 1, bytes, stdin)) > 0) {
        CHECK(count == bytes);
        // Key the visible spill on the flagged WebMs before premultiplied scaling.
        // The lantern glow was composited on a green-to-black backing. Separate
        // its warm emission from that backing, preserving blue hair and costume.
        if (clean) for (size_t i = 0; i < bytes; i += 4) {
            int r = buf[i], g = buf[i+1], b = buf[i+2];
            int excess = g - (r > b ? r : b);
            if (excess > 12) {
                int keep = excess < 54 ? 54 - excess : 0;
                buf[i+3] = buf[i+3] * keep / 42;
                buf[i+1] -= excess - 12;
            }
            if (lantern && frames >= fps && b < 48 && r < 116 &&
                    (i/4) % input < input * 55 / 100 && (i/4) / input > input * 40 / 100) {
                int light = (b - 17) * 3;
                if (r - 39 > light) light = r - 39;
                if (light < 0) light = 0;
                if (light < 70) buf[i+3] = buf[i+3] * light / 70;
            }
        }
        WebPPicture pic;
        CHECK(WebPPictureInit(&pic));
        pic.use_argb = 1;
        pic.width = pic.height = input;
        CHECK(WebPPictureImportRGBA(&pic, buf, input * 4));
        CHECK(WebPPictureRescale(&pic, side, side));
        // Flatten faint VP9 alpha noise, keeping partial opacity along contours.
        for (int y = 0; y < side; ++y) {
            uint32_t *p = pic.argb + y * pic.argb_stride;
            for (int x = 0; x < side; ++x) {
                int alpha = p[x] >> 24;
                if (alpha < 14) p[x] = 0;
                else if (alpha >= 241) p[x] |= 0xff000000;
            }
        }
        CHECK(WebPAnimEncoderAdd(enc, &pic, timestamp, &config));
        WebPPictureFree(&pic);
        timestamp = (++frames * 1000 + fps / 2) / fps;
    }
    free(buf);
    CHECK(feof(stdin));
    CHECK(WebPAnimEncoderAdd(enc, NULL, timestamp, NULL));
    WebPData out = {0};
    CHECK(WebPAnimEncoderAssemble(enc, &out));
    WebPAnimEncoderDelete(enc);
    CHECK(verify(&out, side, timestamp) == 0);
    FILE *file = fopen(argv[5], "wb");
    CHECK(file && fwrite(out.bytes, 1, out.size, file) == out.size && fclose(file) == 0);
    WebPDataClear(&out);
    return 0;
}
