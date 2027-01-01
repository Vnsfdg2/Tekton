use crate::mill_planner::{MillPass, plan_operation_passes};
use crate::model::{
    GrainDirection, Operation, PanelProgram, Point2, groove_uses_saw_blade,
    rabbet_saw_pass_y_coords, tessellate_loop,
};

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn fmt_num(v: f64) -> String {
    let clean = if v.abs() < 1e-6 { 0.0 } else { v };
    let s = format!("{:.4}", clean);
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-0" {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn render_scx_xml(panel: &PanelProgram) -> String {
    render_scx_xml_full(panel, 4.0, 12.0, 12.0, 12.0)
}

pub fn render_scx_xml_with_saw_limits(
    panel: &PanelProgram,
    saw_blade_thickness: f64,
    max_saw_groove_width: f64,
) -> String {
    render_scx_xml_full(panel, saw_blade_thickness, max_saw_groove_width, 12.0, 12.0)
}

/// Element modelu przypisany do zakresu linii w wygenerowanym kodzie SCX XML.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScxLineTarget {
    /// Operacja o indeksie `idx` w `panel.operations` przekazanym do `render_scx_xml_full_with_map`.
    Op(usize),
    /// Obrzeże ściany `Face` (1=dół, 2=góra, 3=lewo, 4=prawo).
    Edge(u8),
}

/// Powiązanie zakresu linii (0-based, włącznie) kodu SCX XML z elementem w podglądzie 2D.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScxLineSpan {
    pub line_start: usize,
    pub line_end: usize,
    pub target: ScxLineTarget,
}

pub fn render_scx_xml_full(
    panel: &PanelProgram,
    saw_blade_thickness: f64,
    max_saw_groove_width: f64,
    top_router_dia: f64,
    bottom_spindle_dia: f64,
) -> String {
    render_scx_xml_full_with_map(
        panel,
        saw_blade_thickness,
        max_saw_groove_width,
        top_router_dia,
        bottom_spindle_dia,
    )
    .0
}

pub fn render_scx_xml_full_with_map(
    panel: &PanelProgram,
    saw_blade_thickness: f64,
    max_saw_groove_width: f64,
    top_router_dia: f64,
    bottom_spindle_dia: f64,
) -> (String, Vec<ScxLineSpan>) {
    let mut out = String::with_capacity(4096);
    let mut line_map: Vec<ScxLineSpan> = Vec::new();
    out.push_str("<?xml version=\"1.0\" encoding=\"utf-8\"?>\r\n");
    out.push_str("<Root Cad=\"BuiltInCad\" version=\"2.0\">\r\n");
    out.push_str("  <Project>\r\n");
    out.push_str("    <Panels>\r\n");

    let mut extra_attrs = String::new();
    if let Some(ref mat) = panel.material {
        if !mat.trim().is_empty() {
            extra_attrs.push_str(&format!(" Material=\"{}\"", xml_escape(mat)));
        }
    }
    match panel.grain {
        GrainDirection::Length => extra_attrs.push_str(" Grain=\"L\""),
        GrainDirection::Width => extra_attrs.push_str(" Grain=\"W\""),
        GrainDirection::None => {}
    }

    out.push_str(&format!(
        "      <Panel IsProduce=\"true\" ID=\"{}\" Name=\"{}\" Length=\"{}\" Width=\"{}\" Thickness=\"{}\"{} MachiningPoint=\"1\">\r\n",
        xml_escape(&panel.id),
        xml_escape(&panel.name),
        fmt_num(panel.length),
        fmt_num(panel.width),
        fmt_num(panel.thickness),
        extra_attrs
    ));

    // Zbierz ewentualne otwory informacyjne (wycięte wcześniej w nestingu) do wplecenia w <Outline> szczeliną 0.01 mm
    let info_holes: Vec<Vec<[f64; 2]>> = panel
        .operations
        .iter()
        .filter_map(|op| {
            if let Operation::MillPocket {
                informative_only: true,
                circle,
                contour,
                ..
            } = op
            {
                let mut pts = if contour.len() >= 3 {
                    tessellate_loop(contour, 10.0)
                } else if let Some((cx, cy, dia)) = *circle {
                    let r = (dia * 0.5).max(1.0);
                    (0..32)
                        .map(|k| {
                            let a = 2.0 * std::f64::consts::PI * (k as f64) / 32.0;
                            [cx + r * a.cos(), cy + r * a.sin()]
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                if pts.len() >= 3 {
                    // Przytnij ewentualne przedłużenia technologiczne (np. +7 mm dla frezu Nestingu)
                    // do obrysu formatki [0..L] × [0..W], aby w <Outline> SCX nie wystawały poza płytę.
                    for q in &mut pts {
                        q[0] = q[0].clamp(0.0, panel.length.max(0.0));
                        q[1] = q[1].clamp(0.0, panel.width.max(0.0));
                    }
                    pts.dedup_by(|a, b| (a[0] - b[0]).hypot(a[1] - b[1]) < 1e-4);
                }
                if pts.len() >= 3 {
                    if let (Some(&first), Some(&last)) = (pts.first(), pts.last()) {
                        if (first[0] - last[0]).hypot(first[1] - last[1]) < 1e-4 {
                            pts.pop();
                        }
                    }
                }
                if pts.len() >= 3 { Some(pts) } else { None }
            } else {
                None
            }
        })
        .collect();

    // Operacje pominięte dla Wiertarki: `MillPocket` z `informative_only`/`Nesting`,
    // `ContourCut` w `Auto`/`Nesting`, oraz jawnie ustawione `OpTarget::Nesting`
    let skip_in_scx = |op: &Operation| -> bool {
        match op {
            Operation::MillPocket {
                informative_only,
                target,
                ..
            } => *informative_only || *target == crate::model::OpTarget::Nesting,
            Operation::ContourCut { target, .. } => *target != crate::model::OpTarget::DrillScx,
            Operation::VerticalDrill { target, .. } | Operation::Groove { target, .. } => {
                *target == crate::model::OpTarget::Nesting
            }
            _ => false,
        }
    };
    let active_ops: Vec<&Operation> = panel
        .operations
        .iter()
        .enumerate()
        .filter(|(idx, op)| !panel.is_op_disabled(*idx) && !skip_in_scx(op))
        .map(|(_, op)| op)
        .collect();

    // <Outline> — jeśli kontur ma łuki `bulge` lub otwory informacyjne z szczeliną 0.01 mm, rozwijamy do punktów dla podglądu w NangXinPCDrillCAM
    out.push_str("        <Outline>\r\n");
    let has_bulges = panel.outline.iter().any(|p| p.bulge.abs() > 1e-6);
    if !info_holes.is_empty() {
        let base_loop: Vec<[f64; 2]> = if panel.outline.len() >= 3 {
            tessellate_loop(&panel.outline, 10.0)
        } else {
            vec![
                [panel.length, panel.width],
                [0.0, panel.width],
                [0.0, 0.0],
                [panel.length, 0.0],
            ]
        };
        let stitched = stitch_informative_holes_avoiding_ops(&base_loop, &info_holes, &active_ops);
        for q in stitched {
            out.push_str(&format!(
                "          <Point X=\"{}\" Y=\"{}\" />\r\n",
                fmt_num(q[0]),
                fmt_num(q[1])
            ));
        }
    } else if has_bulges {
        for q in tessellate_loop(&panel.outline, 10.0) {
            out.push_str(&format!(
                "          <Point X=\"{}\" Y=\"{}\" />\r\n",
                fmt_num(q[0]),
                fmt_num(q[1])
            ));
        }
    } else {
        for pt in &panel.outline {
            if let Some(r2) = pt.radius2 {
                out.push_str(&format!(
                    "          <Point X=\"{}\" Y=\"{}\" Radius2=\"{}\" />\r\n",
                    fmt_num(pt.x),
                    fmt_num(pt.y),
                    fmt_num(r2)
                ));
            } else {
                out.push_str(&format!(
                    "          <Point X=\"{}\" Y=\"{}\" />\r\n",
                    fmt_num(pt.x),
                    fmt_num(pt.y)
                ));
            }
        }
    }
    out.push_str("        </Outline>\r\n");
    out.push_str("        <Innerlines />\r\n");

    // <Machines>
    let has_active_machines = !active_ops.is_empty();
    if !has_active_machines {
        out.push_str("        <Machines />\r\n");
    } else {
        out.push_str("        <Machines>\r\n");
        for (idx, op) in panel.operations.iter().enumerate() {
            if panel.is_op_disabled(idx) || skip_in_scx(op) {
                continue;
            }
            let line_start = out.lines().count();
            match op {
                Operation::HorizontalDrill {
                    face,
                    x,
                    y,
                    z,
                    diameter,
                    depth,
                } => {
                    out.push_str(&format!(
                        "          <Machining Type=\"1\" IsGenCode=\"2\" Face=\"{}\" X=\"{}\" Y=\"{}\" Z=\"{}\" Diameter=\"{}\" Depth=\"{}\" />\r\n",
                        face,
                        fmt_num(*x),
                        fmt_num(*y),
                        fmt_num(*z),
                        fmt_num(*diameter),
                        fmt_num(*depth),
                    ));
                }
                Operation::VerticalDrill {
                    face,
                    x,
                    y,
                    diameter,
                    depth,
                    mill_as_pocket,
                    ..
                } => {
                    if *mill_as_pocket {
                        let r = *diameter * 0.5;
                        let loop_pts = vec![
                            Point2::with_bulge(*x, *y - r, std::f64::consts::FRAC_PI_8.tan()),
                            Point2::with_bulge(*x + r, *y, std::f64::consts::FRAC_PI_8.tan()),
                            Point2::with_bulge(*x, *y + r, std::f64::consts::FRAC_PI_8.tan()),
                            Point2::with_bulge(*x - r, *y, std::f64::consts::FRAC_PI_8.tan()),
                        ];
                        write_type3_closed_pocket(&mut out, *face, *depth, &loop_pts);
                    } else {
                        out.push_str(&format!(
                            "          <Machining Type=\"2\" IsGenCode=\"2\" Face=\"{}\" X=\"{}\" Y=\"{}\" Diameter=\"{}\" Depth=\"{}\" />\r\n",
                            face,
                            fmt_num(*x),
                            fmt_num(*y),
                            fmt_num(*diameter),
                            fmt_num(*depth),
                        ));
                    }
                }
                Operation::LamelloP14 {
                    face,
                    direction,
                    x,
                    y,
                    z,
                    length,
                    width,
                    max_depth,
                } => {
                    out.push_str(&format!(
                        "          <Machining Type=\"1002\" IsGenCode=\"2\" Face=\"{}\" Direction=\"{}\" X=\"{}\" Y=\"{}\" Z=\"{}\" Length=\"{}\" Width=\"{}\" MaxDepth=\"{}\" />\r\n",
                        face,
                        direction,
                        fmt_num(*x),
                        fmt_num(*y),
                        fmt_num(*z),
                        fmt_num(*length),
                        fmt_num(*width),
                        fmt_num(*max_depth),
                    ));
                }
                Operation::LamelloCabineo {
                    face,
                    drills,
                    drill_diameter,
                    depth,
                    collar_depth,
                    collar_contour,
                    ..
                } => {
                    // 1. Jeśli Cabineo ma kołnierz pod zaślepkę, najpierw frezujemy płytkie gniazdo kołnierza górnym wrzecionem ATC (Type="3")
                    if let Some(cd) = collar_depth {
                        if *cd > 0.05 && collar_contour.len() >= 3 {
                            write_type3_closed_pocket(&mut out, *face, *cd, collar_contour);
                        }
                    }
                    // 2. Następnie wykonujemy 3 nakładające się wiercenia pionowe (np. 3 × Ø15 mm)
                    for &(dx, dy) in drills {
                        out.push_str(&format!(
                            "          <Machining Type=\"2\" IsGenCode=\"2\" Face=\"{}\" X=\"{}\" Y=\"{}\" Diameter=\"{}\" Depth=\"{}\" />\r\n",
                            face,
                            fmt_num(dx),
                            fmt_num(dy),
                            fmt_num(*drill_diameter),
                            fmt_num(*depth),
                        ));
                    }
                }
                Operation::Groove {
                    face,
                    x,
                    y,
                    z,
                    end_x,
                    end_y,
                    end_z,
                    depth,
                    width,
                    tool_offset,
                    is_rabbet,
                    prefer_saw,
                    ..
                } => {
                    if groove_uses_saw_blade(
                        *face,
                        *y,
                        *end_y,
                        *width,
                        *is_rabbet,
                        *prefer_saw,
                        saw_blade_thickness,
                        max_saw_groove_width,
                    ) {
                        if *is_rabbet {
                            let pass_ys = rabbet_saw_pass_y_coords(
                                *y,
                                *width,
                                panel.width,
                                saw_blade_thickness,
                            );
                            for py in pass_ys {
                                out.push_str(&format!(
                                    "          <Machining Type=\"4\" IsGenCode=\"2\" Face=\"{}\" X=\"{}\" Y=\"{}\" Z=\"{}\" EndX=\"{}\" EndY=\"{}\" EndZ=\"{}\" Depth=\"{}\" Width=\"{}\" ToolOffset=\"中\" />\r\n",
                                    face,
                                    fmt_num(*x),
                                    fmt_num(py),
                                    fmt_num(*z),
                                    fmt_num(*end_x),
                                    fmt_num(py),
                                    fmt_num(*end_z),
                                    fmt_num(*depth),
                                    fmt_num(saw_blade_thickness),
                                ));
                            }
                        } else {
                            out.push_str(&format!(
                                "          <Machining Type=\"4\" IsGenCode=\"2\" Face=\"{}\" X=\"{}\" Y=\"{}\" Z=\"{}\" EndX=\"{}\" EndY=\"{}\" EndZ=\"{}\" Depth=\"{}\" Width=\"{}\" ToolOffset=\"{}\" />\r\n",
                                face,
                                fmt_num(*x),
                                fmt_num(*y),
                                fmt_num(*z),
                                fmt_num(*end_x),
                                fmt_num(*end_y),
                                fmt_num(*end_z),
                                fmt_num(*depth),
                                fmt_num(*width),
                                xml_escape(tool_offset),
                            ));
                        }
                    } else {
                        let passes = plan_operation_passes(
                            op,
                            panel,
                            top_router_dia,
                            bottom_spindle_dia,
                            saw_blade_thickness,
                            max_saw_groove_width,
                        );
                        for pass in &passes {
                            write_type3_mill_pass(&mut out, pass);
                        }
                    }
                }
                Operation::MillPocket { .. } | Operation::ContourCut { .. } => {
                    let passes = plan_operation_passes(
                        op,
                        panel,
                        top_router_dia,
                        bottom_spindle_dia,
                        saw_blade_thickness,
                        max_saw_groove_width,
                    );
                    for pass in &passes {
                        write_type3_mill_pass(&mut out, pass);
                    }
                }
            }
            let line_end = out.lines().count();
            if line_end > line_start {
                line_map.push(ScxLineSpan {
                    line_start,
                    line_end: line_end - 1,
                    target: ScxLineTarget::Op(idx),
                });
            }
        }
        out.push_str("        </Machines>\r\n");
    }

    // <EdgeGroup> (verified mapping: 1=Bottom, 2=Top, 3=Left, 4=Right)
    out.push_str("        <EdgeGroup X1=\"0\" Y1=\"0\">\r\n");
    for (face, th) in [
        (2u8, panel.edges.face2_top),
        (1u8, panel.edges.face1_bottom),
        (4u8, panel.edges.face4_right),
        (3u8, panel.edges.face3_left),
    ] {
        let ln = out.lines().count();
        out.push_str(&format!(
            "          <Edge Face=\"{face}\" Thickness=\"{}\" Pre_Milling=\"0\" X=\"0\" Y=\"0\" CentralAngle=\"0\" />\r\n",
            fmt_num(th)
        ));
        line_map.push(ScxLineSpan {
            line_start: ln,
            line_end: ln,
            target: ScxLineTarget::Edge(face),
        });
    }
    out.push_str("        </EdgeGroup>\r\n");

    out.push_str("      </Panel>\r\n");
    out.push_str("    </Panels>\r\n");
    out.push_str("  </Project>\r\n");
    out.push_str("</Root>\r\n");
    (out, line_map)
}

/// Zapisuje wyliczone przejście frezowania `Type="3"` (zarówno zamknięte kieszenie `Pocket="1" Closed="1"`,
/// jak i otwarte pojedyncze linie wręgów oraz dwuwrzecionowe podcięcia konturu `Pocket="0" Closed="0"`).
fn write_type3_mill_pass(out: &mut String, pass: &MillPass) {
    let verts = &pass.scx_vertices;
    if verts.len() < 2 {
        return;
    }
    let p0 = verts[0];
    let pocket_str = if pass.pocket { "1" } else { "0" };
    let closed_str = if pass.closed { "1" } else { "0" };
    out.push_str(&format!(
        "          <Machining Type=\"3\" IsGenCode=\"2\" Face=\"{}\" X=\"{}\" Y=\"{}\" Depth=\"{}\" Diameter=\"0\" ToolOffset=\"{}\" DeepOffset=\"0\" Pocket=\"{}\" Closed=\"{}\">\r\n",
        pass.face,
        fmt_num(p0.x),
        fmt_num(p0.y),
        fmt_num(pass.depth),
        xml_escape(pass.scx_tool_offset),
        pocket_str,
        closed_str,
    ));
    out.push_str(
        "            <MillPreDefinedRectangle Length=\"0\" Width=\"0\" X=\"0\" Y=\"0\" Z=\"0\" Radius=\"0\" CornerBotLeft=\"0\" CornerBotRight=\"0\" CornerTopLeft=\"0\" CornerTopRight=\"0\" />\r\n",
    );
    out.push_str("            <Lines>\r\n");
    let n = verts.len();
    let seg_count = if pass.closed { n } else { n - 1 };
    for i in 0..seg_count {
        let cur = verts[i];
        let next = verts[(i + 1) % n];
        // W SyntecCad.config `MillAngle = Angle%Reverse%`, więc łuk CCW (+theta w układzie X,Y) zapisujemy jako `-theta` (np. -90 dla ćwiartki koła).
        let angle_deg = if cur.bulge.abs() < 1e-6 {
            0.0
        } else {
            -(4.0 * cur.bulge.atan()).to_degrees()
        };
        out.push_str(&format!(
            "              <Line LineID=\"{}\" EndX=\"{}\" EndY=\"{}\" Angle=\"{}\" />\r\n",
            i,
            fmt_num(next.x),
            fmt_num(next.y),
            fmt_num(angle_deg),
        ));
    }
    out.push_str("            </Lines>\r\n");
    out.push_str("          </Machining>\r\n");
}

/// Zapisuje zamkniętą kieszeń `Type="3"` (używaną np. dla kołnierza złączki Lamello Cabineo).
fn write_type3_closed_pocket(out: &mut String, face: u8, depth: f64, contour: &[Point2]) {
    let pass = MillPass {
        face,
        depth,
        cutter_dia: 12.0,
        pocket: true,
        closed: true,
        scx_tool_offset: "Undefined",
        scx_vertices: contour.to_vec(),
        centerline_pts: Vec::new(),
        label: String::new(),
    };
    write_type3_mill_pass(out, &pass);
}

fn poly_signed_area(pts: &[[f64; 2]]) -> f64 {
    if pts.len() < 3 {
        return 0.0;
    }
    let mut s = 0.0;
    for i in 0..pts.len() {
        let a = pts[i];
        let b = pts[(i + 1) % pts.len()];
        s += a[0] * b[1] - b[0] * a[1];
    }
    0.5 * s
}

/// Wplata wewnętrzne otwory informacyjne do zewnętrznego `<Outline>` przez szczelinę `0.01 mm`
/// od najbliższej krawędzi zewnętrznej (zgodne z parserem NangXinPCDrillCAM bez `<Innerlines>` ani `IsGenCode="0"`).
pub fn stitch_informative_holes_into_outline(
    outer: &[[f64; 2]],
    holes: &[Vec<[f64; 2]>],
) -> Vec<[f64; 2]> {
    stitch_informative_holes_avoiding_ops(outer, holes, &[])
}

/// Jak [`stitch_informative_holes_into_outline`], ale dodatkowo omija aktywne operacje poziome
/// i pionowe (`HorizontalDrill`, `VerticalDrill`, `Groove`, `LamelloP14`): jeśli najkrótsza szczelina
/// koliduje z operacją (np. otwór poziomy Ø6 na tej samej krawędzi co szczelina w `S01_24`),
/// wybiera następną najkrótszą bezkolizyjną krawędź (np. obróconą o 90° w stronę bliższego boku).
pub fn stitch_informative_holes_avoiding_ops(
    outer: &[[f64; 2]],
    holes: &[Vec<[f64; 2]>],
    active_ops: &[&Operation],
) -> Vec<[f64; 2]> {
    let mut poly = outer.to_vec();
    if poly.len() < 3 {
        return poly;
    }
    if poly_signed_area(&poly) < 0.0 {
        poly.reverse();
    }

    const HALF_SLIT: f64 = 0.005; // 2 * 0.005 = 0.01 mm szczelina

    for raw_hole in holes {
        if raw_hole.len() < 3 {
            continue;
        }
        let mut hole = raw_hole.clone();
        // Otwór musi mieć kierunek przeciwny (CW) do zewnętrznego konturu (CCW)
        if poly_signed_area(&hole) > 0.0 {
            hole.reverse();
        }

        let n_out = poly.len();
        let n_h = hole.len();

        // Zbierz wszystkie pary (krawędź zewnętrzna, punkt na otworze) i posortuj rosnąco po długości szczeliny
        let mut candidates: Vec<(f64, usize, [f64; 2], usize)> = Vec::new();
        for seg_i in 0..n_out {
            let a = poly[seg_i];
            let b = poly[(seg_i + 1) % n_out];
            let dx = b[0] - a[0];
            let dy = b[1] - a[1];
            let l2 = dx * dx + dy * dy;
            if l2 < 1e-4 {
                continue;
            }
            let len = l2.sqrt();
            let margin_t = (0.25 / len).min(0.2);
            for (hi, hp) in hole.iter().enumerate() {
                let raw_t = ((hp[0] - a[0]) * dx + (hp[1] - a[1]) * dy) / l2;
                let t = raw_t.clamp(margin_t, 1.0 - margin_t);
                let q = [a[0] + dx * t, a[1] + dy * t];
                let d2 = (hp[0] - q[0]).powi(2) + (hp[1] - q[1]).powi(2);
                if d2 >= 0.05 * 0.05 {
                    candidates.push((d2, seg_i, q, hi));
                }
            }
        }
        if candidates.is_empty() {
            continue;
        }
        candidates.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

        let shortest_seg = candidates[0].1;
        let shortest_collides =
            slit_collides_with_ops(candidates[0].2, hole[candidates[0].3], active_ops, 2.0);
        // Jeśli najkrótsza szczelina koliduje z operacją, w pierwszej kolejności spróbuj
        // obrócić szczelinę na INNĄ (bliższą wolną) krawędź zewnętrzną (np. o 90° w prawo w S01_24),
        // żeby nie zostawiać szczeliny tuż obok wiertła poziomego na tej samej krawędzi.
        let chosen = if !shortest_collides {
            candidates[0]
        } else {
            candidates
                .iter()
                .find(|&&(_, seg_i, q, hi)| {
                    seg_i != shortest_seg && !slit_collides_with_ops(q, hole[hi], active_ops, 2.0)
                })
                .or_else(|| {
                    candidates
                        .iter()
                        .find(|&&(_, _, q, hi)| !slit_collides_with_ops(q, hole[hi], active_ops, 2.0))
                })
                .copied()
                .unwrap_or(candidates[0])
        };

        let (_, best_seg, best_q, best_hi) = chosen;
        let hp = hole[best_hi];
        let vx = hp[0] - best_q[0];
        let vy = hp[1] - best_q[1];
        let vlen = vx.hypot(vy);
        if vlen < 0.05 {
            continue;
        }
        let dir = [vx / vlen, vy / vlen];
        let perp = [-dir[1], dir[0]];

        let q_in = [best_q[0] + perp[0] * HALF_SLIT, best_q[1] + perp[1] * HALF_SLIT];
        let h_in = [hp[0] + perp[0] * HALF_SLIT, hp[1] + perp[1] * HALF_SLIT];
        let h_out = [hp[0] - perp[0] * HALF_SLIT, hp[1] - perp[1] * HALF_SLIT];
        let q_out = [best_q[0] - perp[0] * HALF_SLIT, best_q[1] - perp[1] * HALF_SLIT];

        let mut next_poly = Vec::with_capacity(n_out + n_h + 4);
        for &pt in &poly[..=best_seg] {
            next_poly.push(pt);
        }
        next_poly.push(q_in);
        next_poly.push(h_in);
        for k in 1..n_h {
            next_poly.push(hole[(best_hi + k) % n_h]);
        }
        next_poly.push(h_out);
        next_poly.push(q_out);
        for &pt in &poly[best_seg + 1..] {
            next_poly.push(pt);
        }
        poly = next_poly;
    }

    poly
}

/// Sprawdza, czy odcinek szczeliny `q -> hp` (z marginesem bezpieczeństwa `2 mm`) koliduje
/// z aktywną operacją poziomą lub pionową.
fn slit_collides_with_ops(
    q: [f64; 2],
    hp: [f64; 2],
    active_ops: &[&Operation],
    horiz_clearance: f64,
) -> bool {
    const CLEARANCE: f64 = 2.0;
    for op in active_ops {
        let collides = match op {
            Operation::HorizontalDrill {
                face,
                x,
                y,
                diameter,
                depth,
                ..
            } => {
                let b0 = [*x, *y];
                let b1 = match face {
                    1 => [*x, *y - *depth],
                    2 => [*x, *y + *depth],
                    3 => [*x - *depth, *y],
                    4 => [*x + *depth, *y],
                    _ => [*x, *y],
                };
                let pad = if *face == 1 || *face == 2 || *face == 3 || *face == 4 {
                    horiz_clearance
                } else {
                    CLEARANCE
                };
                seg_to_seg_dist(q, hp, b0, b1) < (*diameter * 0.5 + pad)
            }
            Operation::VerticalDrill {
                x, y, diameter, ..
            } => point_to_seg_dist([*x, *y], q, hp) < (*diameter * 0.5 + CLEARANCE),
            Operation::Groove {
                x,
                y,
                end_x,
                end_y,
                width,
                ..
            } => seg_to_seg_dist(q, hp, [*x, *y], [*end_x, *end_y]) < (*width * 0.5 + CLEARANCE),
            Operation::LamelloP14 { x, y, .. } => point_to_seg_dist([*x, *y], q, hp) < 15.0,
            _ => false,
        };
        if collides {
            return true;
        }
    }
    false
}

fn point_to_seg_dist(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let l2 = dx * dx + dy * dy;
    if l2 < 1e-9 {
        return (p[0] - a[0]).hypot(p[1] - a[1]);
    }
    let t = (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0);
    let proj = [a[0] + dx * t, a[1] + dy * t];
    (p[0] - proj[0]).hypot(p[1] - proj[1])
}

fn seg_to_seg_dist(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> f64 {
    if segs_intersect(a, b, c, d) {
        return 0.0;
    }
    point_to_seg_dist(a, c, d)
        .min(point_to_seg_dist(b, c, d))
        .min(point_to_seg_dist(c, a, b))
        .min(point_to_seg_dist(d, a, b))
}

fn segs_intersect(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    let cross = |o: [f64; 2], p: [f64; 2], q: [f64; 2]| {
        (p[0] - o[0]) * (q[1] - o[1]) - (p[1] - o[1]) * (q[0] - o[0])
    };
    let d1 = cross(a, b, c);
    let d2 = cross(a, b, d);
    let d3 = cross(c, d, a);
    let d4 = cross(c, d, b);
    ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0))
        && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{EdgeBanding, MillPathConfig};

    #[test]
    fn informative_mill_pocket_omits_type3_and_stitches_outline_with_0_01mm_slit() {
        let panel = PanelProgram {
            id: "INF1".into(),
            name: "INFO_HOLE".into(),
            length: 400.0,
            width: 300.0,
            thickness: 18.0,
            material: None,
            grain: GrainDirection::None,
            outline: vec![
                Point2::new(400.0, 300.0),
                Point2::new(0.0, 300.0),
                Point2::new(0.0, 0.0),
                Point2::new(400.0, 0.0),
            ],
            operations: vec![Operation::MillPocket {
                face: 5,
                depth: 18.1,
                is_through: true,
                circle: Some((200.0, 150.0, 60.0)),
                contour: vec![],
                mill_config: MillPathConfig::default(),
                informative_only: true,
                target: Default::default(),
            }],
            edges: EdgeBanding::default(),
            warnings: vec![],
            flipped_top_bottom: false,
            disabled_ops: Default::default(),
        };

        let xml = render_scx_xml(&panel);
        assert!(
            !xml.contains("Type=\"3\""),
            "Otwór informacyjny nie może generować operacji frezowania Type=\"3\":\n{xml}"
        );
        assert!(
            !xml.contains("IsGenCode=\"0\""),
            "Nie wolno używać IsGenCode=\"0\":\n{xml}"
        );
        assert!(
            xml.contains("<Machines />"),
            "Brak aktywnych operacji => <Machines />:\n{xml}"
        );
        let point_cnt = xml.matches("<Point X=").count();
        assert!(
            point_cnt >= 36,
            "Kontur <Outline> powinien zawierać pętlę otworu połączoną szczeliną (punktów: {point_cnt})"
        );
    }

    #[test]
    fn op_target_controls_scx_emission_for_contour_cut_and_holes() {
        use crate::model::OpTarget;

        let make_panel = |ops| PanelProgram {
            id: "OT1".into(),
            name: "OP_TARGET".into(),
            length: 400.0,
            width: 300.0,
            thickness: 18.0,
            material: None,
            grain: GrainDirection::None,
            outline: vec![
                Point2::new(400.0, 300.0),
                Point2::new(0.0, 300.0),
                Point2::new(0.0, 0.0),
                Point2::new(400.0, 0.0),
            ],
            operations: ops,
            edges: EdgeBanding::default(),
            warnings: vec![],
            flipped_top_bottom: false,
            disabled_ops: Default::default(),
        };

        let cut_auto = make_panel(vec![Operation::ContourCut {
            chain: vec![Point2::new(0.0, 40.0), Point2::new(40.0, 0.0)],
            entry_edge_face: 4,
            exit_edge_face: 1,
            scrap_poly: vec![],
            mill_config: MillPathConfig::default(),
            target: OpTarget::Auto,
        }]);
        assert!(!render_scx_xml(&cut_auto).contains("Type=\"3\""));

        let cut_drill = make_panel(vec![Operation::ContourCut {
            chain: vec![Point2::new(0.0, 40.0), Point2::new(40.0, 0.0)],
            entry_edge_face: 4,
            exit_edge_face: 1,
            scrap_poly: vec![],
            mill_config: MillPathConfig::default(),
            target: OpTarget::DrillScx,
        }]);
        assert!(render_scx_xml(&cut_drill).contains("Type=\"3\""));

        let hole_nest = make_panel(vec![Operation::VerticalDrill {
            face: 5,
            x: 100.0,
            y: 100.0,
            diameter: 8.0,
            depth: 18.0,
            is_through: true,
            target: OpTarget::Nesting,
            mill_as_pocket: false,
        }]);
        assert!(render_scx_xml(&hole_nest).contains("<Machines />"));

        let hole_milled = make_panel(vec![Operation::VerticalDrill {
            face: 5,
            x: 100.0,
            y: 100.0,
            diameter: 35.0,
            depth: 18.0,
            is_through: true,
            target: OpTarget::DrillScx,
            mill_as_pocket: true,
        }]);
        assert!(render_scx_xml(&hole_milled).contains("Type=\"3\""));
    }

    #[test]
    fn slit_rotates_away_from_horizontal_drill_like_s01_24() {
        let outer = vec![[0.0, 292.0], [0.0, 0.0], [584.0, 0.0], [584.0, 292.0]];
        // Uproszczony kontur kapsuły z S01_24 (górny wierzchołek dokładnie na X=539, Y=259.5)
        let hole = vec![
            [531.5, 211.5],
            [546.5, 211.5],
            [546.5, 252.0],
            [539.0, 259.5],
            [531.5, 252.0],
        ];
        // Wiertło poziome Ø6 dokładnie na X=539, Y=292 (jak w S01_24_18x292x584.scx)
        let drill_top = Operation::HorizontalDrill {
            face: 1,
            x: 539.0,
            y: 292.0,
            z: 9.0,
            diameter: 6.0,
            depth: 35.1261,
        };
        let drill_r1 = Operation::HorizontalDrill {
            face: 3,
            x: 584.0,
            y: 242.0,
            z: 9.0,
            diameter: 5.0,
            depth: 39.5,
        };
        let drill_r2 = Operation::HorizontalDrill {
            face: 3,
            x: 584.0,
            y: 210.0,
            z: 9.0,
            diameter: 5.0,
            depth: 39.5,
        };
        let ops: Vec<&Operation> = vec![&drill_top, &drill_r1, &drill_r2];
        let stitched = stitch_informative_holes_avoiding_ops(&outer, &[hole], &ops);

        let hits_top_drill = stitched
            .iter()
            .any(|p| (p[1] - 292.0).abs() < 0.1 && (p[0] - 539.0).abs() < 15.0);
        let exits_right_edge = stitched
            .iter()
            .any(|p| (p[0] - 584.0).abs() < 0.1 && (p[1] > 245.0 || (p[1] > 213.0 && p[1] < 239.0)));
        assert!(
            !hits_top_drill,
            "Szczelina nie może przecinać otworu poziomego Ø6 na górnej krawędzi (539, 292)"
        );
        assert!(
            exits_right_edge,
            "Szczelina powinna obrócić się w stronę bliższej wolnej prawej krawędzi (X=584)"
        );
    }

    #[test]
    fn line_map_tracks_machining_and_edge_lines() {
        use crate::model::OpTarget;
        let panel = PanelProgram {
            id: "MAP1".into(),
            name: "LINE_MAP".into(),
            length: 400.0,
            width: 300.0,
            thickness: 18.0,
            material: None,
            grain: GrainDirection::None,
            outline: vec![
                Point2::new(400.0, 300.0),
                Point2::new(0.0, 300.0),
                Point2::new(0.0, 0.0),
                Point2::new(400.0, 0.0),
            ],
            operations: vec![
                Operation::VerticalDrill {
                    face: 5,
                    x: 50.0,
                    y: 50.0,
                    diameter: 8.0,
                    depth: 12.0,
                    is_through: false,
                    target: OpTarget::Auto,
                    mill_as_pocket: false,
                },
                Operation::VerticalDrill {
                    face: 5,
                    x: 150.0,
                    y: 100.0,
                    diameter: 35.0,
                    depth: 18.0,
                    is_through: true,
                    target: OpTarget::DrillScx,
                    mill_as_pocket: true,
                },
            ],
            edges: EdgeBanding::default(),
            warnings: vec![],
            flipped_top_bottom: false,
            disabled_ops: Default::default(),
        };
        let (xml, map) = render_scx_xml_full_with_map(&panel, 4.0, 7.0, 12.0, 12.0);
        let lines: Vec<&str> = xml.lines().collect();

        let op0 = map
            .iter()
            .find(|s| s.target == ScxLineTarget::Op(0))
            .expect("missing Op(0) span");
        assert_eq!(op0.line_start, op0.line_end);
        assert!(lines[op0.line_start].contains("Type=\"2\""));

        let op1 = map
            .iter()
            .find(|s| s.target == ScxLineTarget::Op(1))
            .expect("missing Op(1) span");
        assert!(op1.line_end > op1.line_start, "Type=\"3\" block should span multiple lines");
        assert!(lines[op1.line_start].contains("Type=\"3\""));
        assert!(lines[op1.line_end].contains("</Machining>"));

        for face in 1u8..=4 {
            let e = map
                .iter()
                .find(|s| s.target == ScxLineTarget::Edge(face))
                .expect("missing Edge span");
            assert!(lines[e.line_start].contains(&format!("Face=\"{face}\"")));
        }
    }
}
