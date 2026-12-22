import java.io.BufferedReader;
import java.io.BufferedWriter;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.StandardCopyOption;
import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.HexFormat;
import java.util.List;

/** 独立 Java 商品导入包装器。由包装器传入请求路径，提交后最后发布清单。 */
public final class ProductAdapter {
    private static final String BUILD_ID = "java-product-adapter@1";
    private static final String[] HEADER = {
        "sku", "product_name", "qty", "unit_price", "amount", "updated_at"
    };

    public static void main(String[] args) throws Exception {
        String request = null;
        if (args.length == 2 && "--request".equals(args[0])) {
            request = args[1];
        } else if (args.length == 1 && "--request-env".equals(args[0])) {
            request = System.getenv("DATAREPRO_JAVA_REQUEST");
        }
        if (request == null || request.isEmpty()) {
            System.err.println("用法: ProductAdapter --request <request.json>");
            System.exit(2);
        }
        String raw = Files.readString(Path.of(request), StandardCharsets.UTF_8);
        String invocationId = jsonString(raw, "invocation_id");
        Path input = Path.of(jsonString(raw, "input_path"));
        Path seed = Path.of(jsonString(raw, "seed_ref"));
        Path work = Path.of(jsonString(raw, "work_dir"));
        Path output = Path.of(jsonString(raw, "output_dir"));
        Files.createDirectories(work);
        Files.createDirectories(output);
        Files.copy(seed, work.resolve("seed_copy.dat"), StandardCopyOption.REPLACE_EXISTING);

        List<String> lines = Files.readAllLines(input, StandardCharsets.UTF_8);
        if (lines.isEmpty() || !String.join(",", HEADER).equals(lines.get(0))) {
            System.err.println("商品表头与样例契约不符");
            System.exit(1);
        }
        Path records = output.resolve("records.jsonl");
        int count = 0;
        try (BufferedWriter writer = Files.newBufferedWriter(records, StandardCharsets.UTF_8)) {
            for (int i = 1; i < lines.size(); i++) {
                if (lines.get(i).isEmpty()) {
                    continue;
                }
                String[] cols = splitCsv(lines.get(i));
                if (cols.length != HEADER.length) {
                    throw new IllegalArgumentException("列数不符");
                }
                count++;
                writer.write(recordJson(count, cols));
                writer.write('\n');
            }
        }

        String manifest = "{\n"
            + "  \"protocol\": 1,\n"
            + "  \"source_kind\": \"committed_import\",\n"
            + "  \"invocation_id\": " + quote(invocationId) + ",\n"
            + "  \"build_id\": " + quote(BUILD_ID) + ",\n"
            + "  \"status\": \"succeeded\",\n"
            + "  \"commit_status\": \"committed\",\n"
            + "  \"row_count\": " + count + ",\n"
            + "  \"fields\": [\n"
            + field("sku", "text") + ",\n"
            + field("product_name", "text") + ",\n"
            + field("qty", "integer") + ",\n"
            + field("unit_price", "decimal") + ",\n"
            + field("amount", "decimal") + ",\n"
            + field("updated_at", "date_time") + "\n"
            + "  ],\n"
            + "  \"records_digest\": " + quote(sha256File(records)) + ",\n"
            + "  \"records_file\": \"records.jsonl\"\n"
            + "}\n";
        Path tmp = output.resolve("manifest.json.tmp");
        Path dest = output.resolve("manifest.json");
        Files.writeString(tmp, manifest, StandardCharsets.UTF_8);
        Files.move(tmp, dest, StandardCopyOption.REPLACE_EXISTING, StandardCopyOption.ATOMIC_MOVE);
    }

    private static String recordJson(int ordinal, String[] cols) {
        return "{\"ordinal\":" + ordinal
            + ",\"fields\":{"
            + "\"sku\":{\"type\":\"text\",\"value\":" + quote(cols[0]) + "},"
            + "\"product_name\":{\"type\":\"text\",\"value\":" + quote(cols[1]) + "},"
            + "\"qty\":{\"type\":\"integer\",\"value\":" + Integer.parseInt(cols[2]) + "},"
            + "\"unit_price\":{\"type\":\"decimal\",\"value\":" + quote(cols[3]) + "},"
            + "\"amount\":{\"type\":\"decimal\",\"value\":" + quote(cols[4]) + "},"
            + "\"updated_at\":{\"type\":\"date_time\",\"value\":" + quote(cols[5]) + "}"
            + "},\"source_refs\":[{"
            + "\"logical_row\":" + ordinal
            + ",\"physical_start_row\":" + (ordinal + 1)
            + ",\"physical_end_row\":" + (ordinal + 1)
            + ",\"origin_row\":" + ordinal
            + "}]}";
    }

    private static String field(String name, String type) {
        return "    { \"name\": " + quote(name) + ", \"field_type\": " + quote(type)
            + ", \"nullable\": false }";
    }

    private static String[] splitCsv(String line) {
        List<String> cols = new ArrayList<>();
        StringBuilder cur = new StringBuilder();
        boolean quoted = false;
        for (int i = 0; i < line.length(); i++) {
            char c = line.charAt(i);
            if (c == '"') {
                quoted = !quoted;
            } else if (c == ',' && !quoted) {
                cols.add(cur.toString());
                cur.setLength(0);
            } else {
                cur.append(c);
            }
        }
        cols.add(cur.toString());
        return cols.toArray(String[]::new);
    }

    private static String jsonString(String json, String key) {
        String needle = "\"" + key + "\"";
        int at = json.indexOf(needle);
        if (at < 0) {
            throw new IllegalArgumentException("缺少字段 " + key);
        }
        int colon = json.indexOf(':', at + needle.length());
        int start = json.indexOf('"', colon + 1);
        StringBuilder out = new StringBuilder();
        for (int i = start + 1; i < json.length(); i++) {
            char c = json.charAt(i);
            if (c == '\\') {
                char n = json.charAt(++i);
                out.append(n == 'n' ? '\n' : n);
            } else if (c == '"') {
                return out.toString();
            } else {
                out.append(c);
            }
        }
        throw new IllegalArgumentException("字段未结束 " + key);
    }

    private static String quote(String value) {
        StringBuilder out = new StringBuilder("\"");
        for (int i = 0; i < value.length(); i++) {
            char c = value.charAt(i);
            switch (c) {
                case '\\' -> out.append("\\\\");
                case '"' -> out.append("\\\"");
                case '\n' -> out.append("\\n");
                default -> out.append(c);
            }
        }
        return out.append('"').toString();
    }

    private static String sha256File(Path path) throws Exception {
        MessageDigest digest = MessageDigest.getInstance("SHA-256");
        digest.update(Files.readAllBytes(path));
        return "sha256:" + HexFormat.of().formatHex(digest.digest());
    }
}
