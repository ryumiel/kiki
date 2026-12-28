// quad_math_test.cpp — pure C++ unit tests for compute_quad_layers()

#include "quad_math.h"

#include <cmath>
#include <cstdio>
#include <cstring>

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

// Keep checks active under NDEBUG and stop the case before dependent accesses.
#define CHECK(condition)                                                   \
    do {                                                                   \
        if (!(condition)) {                                                \
            std::fprintf(stderr, "  FAIL: %s: %s\n", __func__, #condition); \
            return 1;                                                      \
        }                                                                  \
    } while (false)

static LayoutDescriptor make_empty_layout() {
    LayoutDescriptor l{};
    l.widget_count = 0;
    l.cylinder_radius_m = 1.5f;
    return l;
}

static WidgetEntry make_widget(float yaw, float height, float width,
                               float u0, float v0, float u1, float v1,
                               uint8_t slices = 1, uint8_t visibility = 1) {
    WidgetEntry w{};
    w.cylinder_placement[0] = yaw;
    w.cylinder_placement[1] = height;
    w.cylinder_placement[2] = width;
    w.cylinder_placement[3] = 0.0f;
    w.uv_rect[0] = u0;
    w.uv_rect[1] = v0;
    w.uv_rect[2] = u1;
    w.uv_rect[3] = v1;
    w.slice_count = slices;
    w.visibility = visibility;
    w.source = 0;
    w.widget_kind = 0;
    return w;
}

static bool approx_eq(float a, float b, float eps = 1e-4f) {
    return std::fabs(a - b) < eps;
}

// ---------------------------------------------------------------------------
// Test cases
// ---------------------------------------------------------------------------

static int test_single_widget_produces_correct_geometry() {
    LayoutDescriptor layout = make_empty_layout();
    layout.cylinder_radius_m = 1.5f;
    layout.widget_count = 1;
    layout.widgets[0] = make_widget(
        /*yaw=*/0.0f, /*height=*/0.0f, /*width=*/0.6f,
        /*u0=*/0.0f, /*v0=*/0.0f, /*u1=*/0.3f, /*v1=*/0.15f,
        /*slices=*/1, /*visibility=*/1);

    auto geoms = compute_quad_layers(&layout, 2048, 2048, 64);

    CHECK(geoms.size() == 1);
    const QuadGeometry& g = geoms[0];

    // Single slice, yaw=0, centerOffset=0 → yaw stays 0
    // orientation: y=sin(0)=0, w=cos(0)=1
    CHECK(approx_eq(g.orientation[0], 0.0f));
    CHECK(approx_eq(g.orientation[1], 0.0f));
    CHECK(approx_eq(g.orientation[2], 0.0f));
    CHECK(approx_eq(g.orientation[3], 1.0f));

    // position: sin(0)*1.5=0, height=0, -cos(0)*1.5=-1.5
    CHECK(approx_eq(g.position[0], 0.0f));
    CHECK(approx_eq(g.position[1], 0.0f));
    CHECK(approx_eq(g.position[2], -1.5f));

    // size.width = 0.6/1 = 0.6
    CHECK(approx_eq(g.size[0], 0.6f));

    // imageRect x=0, y=0
    CHECK(g.imageRect[0] == 0);
    CHECK(g.imageRect[1] == 0);
    // imageRect width = ceil(0.3*2048) - floor(0*2048) = 615
    CHECK(g.imageRect[2] > 0);
    CHECK(g.imageRect[3] > 0);

    std::printf("  PASS: test_single_widget_produces_correct_geometry\n");
    return 0;
}

static int test_multi_slice_widget_produces_n_quads() {
    LayoutDescriptor layout = make_empty_layout();
    layout.cylinder_radius_m = 1.5f;
    layout.widget_count = 1;
    layout.widgets[0] = make_widget(
        0.0f, 0.0f, 1.2f,
        0.0f, 0.0f, 0.6f, 0.3f,
        /*slices=*/4, /*visibility=*/1);

    auto geoms = compute_quad_layers(&layout, 2048, 2048, 64);

    CHECK(geoms.size() == 4);

    // Each slice should have the same height_m (position[1])
    for (const auto& g : geoms) {
        CHECK(approx_eq(g.position[1], 0.0f));
    }

    // All slices should have width = total_width / sliceCount = 1.2/4 = 0.3
    for (const auto& g : geoms) {
        CHECK(approx_eq(g.size[0], 0.3f));
    }

    std::printf("  PASS: test_multi_slice_widget_produces_n_quads\n");
    return 0;
}

static int test_invisible_widget_skipped() {
    LayoutDescriptor layout = make_empty_layout();
    layout.cylinder_radius_m = 1.5f;
    layout.widget_count = 2;
    layout.widgets[0] = make_widget(0.0f, 0.0f, 0.6f, 0.0f, 0.0f, 0.3f, 0.15f,
                                    1, /*visibility=*/0);
    layout.widgets[1] = make_widget(0.0f, 0.5f, 0.4f, 0.5f, 0.0f, 0.8f, 0.2f,
                                    1, /*visibility=*/1);

    auto geoms = compute_quad_layers(&layout, 2048, 2048, 64);

    // Only the visible widget should produce a quad
    CHECK(geoms.size() == 1);
    CHECK(approx_eq(geoms[0].position[1], 0.5f));

    std::printf("  PASS: test_invisible_widget_skipped\n");
    return 0;
}

static int test_zero_widgets_produces_empty() {
    LayoutDescriptor layout = make_empty_layout();
    layout.widget_count = 0;

    auto geoms = compute_quad_layers(&layout, 2048, 2048, 64);

    CHECK(geoms.empty());

    std::printf("  PASS: test_zero_widgets_produces_empty\n");
    return 0;
}

static int test_max_quads_cap_respected() {
    LayoutDescriptor layout = make_empty_layout();
    layout.cylinder_radius_m = 1.5f;
    // 4 widgets × 3 slices = 12 potential quads; cap at 7
    layout.widget_count = 4;
    for (uint32_t i = 0; i < 4; ++i) {
        layout.widgets[i] = make_widget(
            0.0f, static_cast<float>(i) * 0.2f, 0.6f,
            0.0f, 0.0f, 0.3f, 0.15f,
            /*slices=*/3, /*visibility=*/1);
    }

    auto geoms = compute_quad_layers(&layout, 2048, 2048, /*maxQuads=*/7);

    CHECK(geoms.size() == 7);

    std::printf("  PASS: test_max_quads_cap_respected\n");
    return 0;
}

static int test_cylinder_radius_fallback() {
    LayoutDescriptor layout = make_empty_layout();
    layout.cylinder_radius_m = 0.0f;  // invalid → should fall back to 1.5
    layout.widget_count = 1;
    layout.widgets[0] = make_widget(0.0f, 0.0f, 0.6f,
                                    0.0f, 0.0f, 0.3f, 0.15f,
                                    1, 1);

    auto geoms = compute_quad_layers(&layout, 2048, 2048, 64);

    CHECK(geoms.size() == 1);

    // With yaw=0 and radius=1.5 (fallback), position.z = -cos(0)*1.5 = -1.5
    CHECK(approx_eq(geoms[0].position[2], -1.5f));

    std::printf("  PASS: test_cylinder_radius_fallback\n");
    return 0;
}

// ---------------------------------------------------------------------------
// main
// ---------------------------------------------------------------------------

static int test_slices_face_the_cylinder_axis() {
    for (float yaw : {-0.785398163f, 0.0f, 0.785398163f}) {
        LayoutDescriptor layout = make_empty_layout();
        layout.cylinder_radius_m = 1.5f;
        layout.widget_count = 1;
        layout.widgets[0] = make_widget(yaw, 0.2f, 0.6f, 0.0f, 0.0f, 0.3f, 0.15f, 3, 1);
        const auto geoms = compute_quad_layers(&layout, 2048, 2048, 64);
        if (geoms.size() != 3) {
            std::fputs("  FAIL: expected three cylinder slices\n", stderr);
            return 1;
        }
        for (const auto& geom : geoms) {
            // OpenXR's visible front normal is local +Z rotated by the quaternion.
            const float normalX = 2.0f * geom.orientation[1] * geom.orientation[3];
            const float normalZ = 1.0f - 2.0f * geom.orientation[1] * geom.orientation[1];
            const float inwardDot = (-geom.position[0] * normalX - geom.position[2] * normalZ) / 1.5f;
            if (inwardDot < 0.9999f) {
                std::fprintf(stderr, "  FAIL: yaw %.3f slice normal faces away from axis (dot %.3f)\n", yaw, inwardDot);
                return 1;
            }
        }
    }
    std::puts("  PASS: test_slices_face_the_cylinder_axis");
    return 0;
}

int main() {
    std::printf("Running quad_math tests...\n");

    int failures = 0;

    auto run = [&](int (*fn)(), const char* name) {
        (void)name;
        try {
            failures += fn();
        } catch (...) {
            std::printf("  FAIL (exception): %s\n", name);
            ++failures;
        }
    };

    run(test_single_widget_produces_correct_geometry,
        "test_single_widget_produces_correct_geometry");
    run(test_multi_slice_widget_produces_n_quads,
        "test_multi_slice_widget_produces_n_quads");
    run(test_invisible_widget_skipped,
        "test_invisible_widget_skipped");
    run(test_zero_widgets_produces_empty,
        "test_zero_widgets_produces_empty");
    run(test_max_quads_cap_respected,
        "test_max_quads_cap_respected");
    run(test_cylinder_radius_fallback,
        "test_cylinder_radius_fallback");
    run(test_slices_face_the_cylinder_axis,
        "test_slices_face_the_cylinder_axis");

    if (failures == 0) {
        std::printf("All tests passed.\n");
    } else {
        std::printf("%d test(s) FAILED.\n", failures);
    }

    return failures == 0 ? 0 : 1;
}
