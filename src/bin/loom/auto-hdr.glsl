// Auto HDR for an SDR window on a PQ/BT.2020 output.
//
// The scoped window shader captures the already-composited window in the output
// framebuffer, which is PQ-encoded when the output is in HDR. Decode to linear
// light, expand SDR highlights with a luminance-dependent gain, and re-encode.
// Colours keep their chromaticity; only luminance is expanded.
//
// The helper substitutes @SDR_REF@ (the output's SDR white, i.e. the luminance
// at which the compositor encoded the SDR window) and @SDR_WHITE@ (the target
// white for this application). @PEAK@ caps the expanded highlights.

#define SDR_REF @SDR_REF@
#define SDR_WHITE @SDR_WHITE@
#define PEAK @PEAK@

float pq_eotf(float n) {
    float m1 = 0.1593017578125;
    float m2 = 78.84375;
    float c1 = 0.8359375;
    float c2 = 18.8515625;
    float c3 = 18.6875;
    float p = pow(max(n, 0.0), 1.0 / m2);
    float num = max(p - c1, 0.0);
    float den = max(c2 - c3 * p, 1e-6);
    return pow(num / den, 1.0 / m1);
}

float pq_inv_eotf(float y) {
    float m1 = 0.1593017578125;
    float m2 = 78.84375;
    float c1 = 0.8359375;
    float c2 = 18.8515625;
    float c3 = 18.6875;
    float ym = pow(max(y, 0.0), m1);
    return pow((c1 + c2 * ym) / (1.0 + c3 * ym), m2);
}

vec3 pq_eotf3(vec3 n) {
    return vec3(pq_eotf(n.r), pq_eotf(n.g), pq_eotf(n.b));
}

vec3 pq_inv3(vec3 y) {
    return vec3(pq_inv_eotf(y.r), pq_inv_eotf(y.g), pq_inv_eotf(y.b));
}

vec4 global_color(vec3 c) {
    vec4 s = tex2D_screen(c.xy);
    float a = max(s.a, 1e-5);
    vec3 encoded = s.rgb / a;

    // PQ is normalised to 10,000 cd/m².
    vec3 linear = pq_eotf3(encoded) * 10000.0;
    float y = dot(linear, vec3(0.2627, 0.6780, 0.0593));

    if (y > 1e-4) {
        // At the SDR reference white the gain is SDR_WHITE/SDR_REF; highlights get more.
        float gain = 1.0 + (SDR_WHITE / SDR_REF - 1.0) * (y / SDR_REF);
        float yout = min(y * gain, PEAK);
        linear *= yout / y;
        return vec4(pq_inv3(linear / 10000.0) * a, a);
    }
    return vec4(0.0, 0.0, 0.0, a);
}
