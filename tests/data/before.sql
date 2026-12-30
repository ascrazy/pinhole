-- What the server had for a mapper before phones kept everything themselves, made by the last version that did
-- so. `the-user` stands for their ID. The photos are those of `png` in phone/tests/common.
--
-- ...101 is published, ...102 on its way, ...103 half decided, ...104 skipped, ...105 needs its place, and ...106
-- is not read. ...201 is the decision that led to the last revision of ...103.

INSERT INTO walks (id, title, created_at, user_id) VALUES
  ('0193f0c2-0000-7000-8000-000000000001', NULL, 1, 'the-user');

INSERT INTO photos (id, sha256, mime_type, byte_size, width, height, original_filename, exif_lat, exif_lon, exif_accuracy_m, captured_local, captured_offset, captured_at, imported_at, purged_at, shrunk_at) VALUES
  ('01a2c796-6e1b-73e3-a778-aa3b869e89a4', 'c96f78d4e7747f9ad18334a9da6e78f18fd55348b8779a2d74fea5ce9e831c5b', 'image/png', 274, 8, 6, NULL, 52.5, 52.5, NULL, NULL, NULL, NULL, 1, NULL, NULL),
  ('01a2c796-702f-72f3-8cf2-7c4bef9ee5ed', '73e303f4b21100c2f7f3b44f990ad81d6c6aeafd7857f00fe74ea29e021ede5c', 'image/png', 274, 8, 6, NULL, 52.5, 52.5, NULL, NULL, NULL, NULL, 1, NULL, NULL),
  ('01a2c796-7046-7565-b74f-c110501671c4', 'a90804c9fa055bb15a018238e706fbc02ff547f8b332f1847a1825b5201fbfb6', 'image/png', 274, 8, 6, NULL, 52.5, 52.5, NULL, NULL, NULL, NULL, 1, NULL, NULL),
  ('01a2c796-704e-7577-a23c-7d42ea9266aa', 'fbea04ef344303777e0da73e97838005e79a2fdfca6123e1e11564e500c76df9', 'image/png', 274, 8, 6, NULL, 52.5, 52.5, NULL, NULL, NULL, NULL, 1, NULL, NULL),
  ('01a2c796-7053-737e-9101-350d575b3ccd', '425598cd1ccdf3042f70e11311108fb6df20a3af547b79957c1134a80257668e', 'image/png', 274, 8, 6, NULL, 52.5, 52.5, NULL, NULL, NULL, NULL, 1, NULL, NULL),
  ('01a2c796-7058-75a2-a3da-cbbab7e7bcad', '69e924b34107459e67ab8f1262e87f36ab4ced54bdc7904b2e4108e50eb9abce', 'image/png', 274, 8, 6, NULL, 52.5, 52.5, NULL, NULL, NULL, NULL, 1, NULL, NULL);

INSERT INTO tickets (id, walk_id, state, generation, revision, lat, lon, location_source, place_answer, place_answered_by, target_type, target_id, new_lat, new_lon, current_search_id, current_snapshot_id, created_at, updated_at, new_kind, send_problem, replaces_id) VALUES
  ('0193f0c2-0000-7000-8000-000000000101', '0193f0c2-0000-7000-8000-000000000001', 'sent', 1, 7, 52.5, 52.5, 'exif', 'new', 'user', NULL, NULL, 52.5, 52.5, '01a2c796-6e20-714b-a15f-6a4f880af085', NULL, 1, 1798644854324, 'shop=bakery', NULL, NULL),
  ('0193f0c2-0000-7000-8000-000000000102', '0193f0c2-0000-7000-8000-000000000001', 'ready', 1, 6, 52.5, 52.5, 'exif', 'new', 'user', NULL, NULL, 52.5, 52.5, '01a2c796-7040-76fb-b855-09626e757078', NULL, 1, 6, 'shop=bakery', 'unavailable', NULL),
  ('0193f0c2-0000-7000-8000-000000000103', '0193f0c2-0000-7000-8000-000000000001', 'needs_review', 1, 6, 52.5, 52.5, 'exif', 'new', 'user', NULL, NULL, 52.5, 52.5, '01a2c796-704c-70fb-b6c2-81cc95b5464b', NULL, 1, 5, 'shop=bakery', NULL, NULL),
  ('0193f0c2-0000-7000-8000-000000000104', '0193f0c2-0000-7000-8000-000000000001', 'skipped', 1, 4, 52.5, 52.5, 'exif', NULL, NULL, NULL, NULL, NULL, NULL, '01a2c796-7052-7049-af14-adc88c7cf419', NULL, 1, 7, NULL, NULL, NULL),
  ('0193f0c2-0000-7000-8000-000000000105', '0193f0c2-0000-7000-8000-000000000001', 'needs_choice', 1, 3, 52.5, 52.5, 'exif', NULL, NULL, NULL, NULL, NULL, NULL, '01a2c796-7058-75a2-a3da-cbb98877cbc8', NULL, 1, 3, NULL, NULL, NULL),
  ('0193f0c2-0000-7000-8000-000000000106', '0193f0c2-0000-7000-8000-000000000001', 'working', 1, 1, 52.5, 52.5, 'exif', NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, 1, 1, NULL, NULL, NULL);

INSERT INTO ticket_photos (ticket_id, photo_id, position, reading_id) VALUES
  ('0193f0c2-0000-7000-8000-000000000101', '01a2c796-6e1b-73e3-a778-aa3b869e89a4', 0, '01a2c796-6e1d-772c-8b9f-e6154bea618d'),
  ('0193f0c2-0000-7000-8000-000000000102', '01a2c796-702f-72f3-8cf2-7c4bef9ee5ed', 0, '01a2c796-703a-7084-846c-14299b1be440'),
  ('0193f0c2-0000-7000-8000-000000000103', '01a2c796-7046-7565-b74f-c110501671c4', 0, '01a2c796-7049-7769-b8fe-2db9df8bde60'),
  ('0193f0c2-0000-7000-8000-000000000104', '01a2c796-704e-7577-a23c-7d42ea9266aa', 0, '01a2c796-7050-73c1-b423-485c470e3c3d'),
  ('0193f0c2-0000-7000-8000-000000000105', '01a2c796-7053-737e-9101-350d575b3ccd', 0, '01a2c796-7055-70bc-8147-2a5aa86af3b4'),
  ('0193f0c2-0000-7000-8000-000000000106', '01a2c796-7058-75a2-a3da-cbbab7e7bcad', 0, NULL);

INSERT INTO searches (id, ticket_id, lat, lon, radius_m, provider, query_version, data_as_of, hidden_count, suggested_answer, fetched_at, model, none_chance, suggested_kind) VALUES
  ('01a2c796-6e20-714b-a15f-6a4f880af085', '0193f0c2-0000-7000-8000-000000000101', 52.5, 52.5, 340, 'overpass', 3, NULL, 0, NULL, 3, NULL, NULL, NULL),
  ('01a2c796-7040-76fb-b855-09626e757078', '0193f0c2-0000-7000-8000-000000000102', 52.5, 52.5, 340, 'overpass', 3, NULL, 0, NULL, 3, NULL, NULL, NULL),
  ('01a2c796-704c-70fb-b6c2-81cc95b5464b', '0193f0c2-0000-7000-8000-000000000103', 52.5, 52.5, 340, 'overpass', 3, NULL, 0, NULL, 3, NULL, NULL, NULL),
  ('01a2c796-7052-7049-af14-adc88c7cf419', '0193f0c2-0000-7000-8000-000000000104', 52.5, 52.5, 340, 'overpass', 3, NULL, 0, NULL, 3, NULL, NULL, NULL),
  ('01a2c796-7058-75a2-a3da-cbb98877cbc8', '0193f0c2-0000-7000-8000-000000000105', 52.5, 52.5, 340, 'overpass', 3, NULL, 0, NULL, 3, NULL, NULL, NULL);

INSERT INTO candidates (search_id, osm_type, osm_id, osm_version, lat, lon, distance_m, rank, tags_json, reasons_json, chance) VALUES
  ('01a2c796-6e20-714b-a15f-6a4f880af085', 'node', 5, 1, 52.5, 52.5, 0.0, 1, '{"name":"Bakkerij","shop":"bakery"}', '[]', NULL),
  ('01a2c796-7040-76fb-b855-09626e757078', 'node', 5, 1, 52.5, 52.5, 0.0, 1, '{"name":"Bakkerij","shop":"bakery"}', '[]', NULL),
  ('01a2c796-7040-76fb-b855-09626e757078', 'node', 1001, 1, 52.5, 52.5, 0.0, 2, '{"name":"Sent","shop":"bakery"}', '[]', NULL),
  ('01a2c796-704c-70fb-b6c2-81cc95b5464b', 'node', 5, 1, 52.5, 52.5, 0.0, 1, '{"name":"Bakkerij","shop":"bakery"}', '[]', NULL),
  ('01a2c796-704c-70fb-b6c2-81cc95b5464b', 'node', 1001, 1, 52.5, 52.5, 0.0, 2, '{"name":"Sent","shop":"bakery"}', '[]', NULL),
  ('01a2c796-7052-7049-af14-adc88c7cf419', 'node', 5, 1, 52.5, 52.5, 0.0, 1, '{"name":"Bakkerij","shop":"bakery"}', '[]', NULL),
  ('01a2c796-7052-7049-af14-adc88c7cf419', 'node', 1001, 1, 52.5, 52.5, 0.0, 2, '{"name":"Sent","shop":"bakery"}', '[]', NULL),
  ('01a2c796-7058-75a2-a3da-cbb98877cbc8', 'node', 5, 1, 52.5, 52.5, 0.0, 1, '{"name":"Bakkerij","shop":"bakery"}', '[]', NULL),
  ('01a2c796-7058-75a2-a3da-cbb98877cbc8', 'node', 1001, 1, 52.5, 52.5, 0.0, 2, '{"name":"Sent","shop":"bakery"}', '[]', NULL);

INSERT INTO readings (id, photo_id, status, model, prompt_version, schema_version, sent_sha256, sent_width, sent_height, raw_response_json, provider_request_id, input_tokens, output_tokens, error_code, started_at, finished_at) VALUES
  ('01a2c796-6e1d-772c-8b9f-e6154bea618d', '01a2c796-6e1b-73e3-a778-aa3b869e89a4', 'succeeded', 'm', 1, 1, 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 1, 1, NULL, NULL, NULL, NULL, NULL, 2, 2),
  ('01a2c796-703a-7084-846c-14299b1be440', '01a2c796-702f-72f3-8cf2-7c4bef9ee5ed', 'succeeded', 'm', 1, 1, 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 1, 1, NULL, NULL, NULL, NULL, NULL, 2, 2),
  ('01a2c796-7049-7769-b8fe-2db9df8bde60', '01a2c796-7046-7565-b74f-c110501671c4', 'succeeded', 'm', 1, 1, 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 1, 1, NULL, NULL, NULL, NULL, NULL, 2, 2),
  ('01a2c796-7050-73c1-b423-485c470e3c3d', '01a2c796-704e-7577-a23c-7d42ea9266aa', 'succeeded', 'm', 1, 1, 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 1, 1, NULL, NULL, NULL, NULL, NULL, 2, 2),
  ('01a2c796-7055-70bc-8147-2a5aa86af3b4', '01a2c796-7053-737e-9101-350d575b3ccd', 'succeeded', 'm', 1, 1, 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 1, 1, NULL, NULL, NULL, NULL, NULL, 2, 2);

INSERT INTO facts (id, reading_id, kind, value_json, quote, owner, certainty, temporary, x, y, w, h) VALUES
  ('01a2c796-6e1d-772c-8b9f-e61655a423f7', '01a2c796-6e1d-772c-8b9f-e6154bea618d', 'name', '{"text":"Bakkerij"}', 'B', 'business', 'clear', 0, 0.001, 0.001, 0.008, 0.008),
  ('01a2c796-6e1e-760f-a666-e0132b845b14', '01a2c796-6e1d-772c-8b9f-e6154bea618d', 'category', '{"text":"bakery"}', NULL, 'business', 'clear', 0, NULL, NULL, NULL, NULL),
  ('01a2c796-703b-724f-9055-37f9ac724292', '01a2c796-703a-7084-846c-14299b1be440', 'name', '{"text":"Bakkerij"}', 'B', 'business', 'clear', 0, 0.001, 0.001, 0.008, 0.008),
  ('01a2c796-703b-724f-9055-37fa5e45cc9c', '01a2c796-703a-7084-846c-14299b1be440', 'category', '{"text":"bakery"}', NULL, 'business', 'clear', 0, NULL, NULL, NULL, NULL),
  ('01a2c796-704a-73a7-bf09-f8bafb012360', '01a2c796-7049-7769-b8fe-2db9df8bde60', 'name', '{"text":"Bakkerij"}', 'B', 'business', 'clear', 0, 0.001, 0.001, 0.008, 0.008),
  ('01a2c796-704a-73a7-bf09-f8bb375aef3d', '01a2c796-7049-7769-b8fe-2db9df8bde60', 'category', '{"text":"bakery"}', NULL, 'business', 'clear', 0, NULL, NULL, NULL, NULL),
  ('01a2c796-7050-73c1-b423-485d485ffd6b', '01a2c796-7050-73c1-b423-485c470e3c3d', 'name', '{"text":"Bakkerij"}', 'B', 'business', 'clear', 0, 0.001, 0.001, 0.008, 0.008),
  ('01a2c796-7050-73c1-b423-485ed98964e4', '01a2c796-7050-73c1-b423-485c470e3c3d', 'category', '{"text":"bakery"}', NULL, 'business', 'clear', 0, NULL, NULL, NULL, NULL),
  ('01a2c796-7055-70bc-8147-2a5b040988b2', '01a2c796-7055-70bc-8147-2a5aa86af3b4', 'name', '{"text":"Bakkerij"}', 'B', 'business', 'clear', 0, 0.001, 0.001, 0.008, 0.008),
  ('01a2c796-7056-702f-a2ef-126d89943d0d', '01a2c796-7055-70bc-8147-2a5aa86af3b4', 'category', '{"text":"bakery"}', NULL, 'business', 'clear', 0, NULL, NULL, NULL, NULL);

INSERT INTO edits (id, ticket_id, snapshot_id, rules_version, status, created_at, updated_at) VALUES
  ('01a2c796-6e21-70f5-9e70-7471d21351c0', '0193f0c2-0000-7000-8000-000000000101', NULL, 3, 'approved', 4, 6),
  ('01a2c796-7042-7473-a284-05332f219b8a', '0193f0c2-0000-7000-8000-000000000102', NULL, 3, 'approved', 4, 6),
  ('01a2c796-704d-724b-a3d9-51f17f80517d', '0193f0c2-0000-7000-8000-000000000103', NULL, 3, 'open', 4, 5);

INSERT INTO changes (id, edit_id, tag_key, action, source, fact_id, optional, old_value, suggested_value, final_value, issues_json, decision, decided_by) VALUES
  ('01a2c796-6e21-70f5-9e70-747228083639', '01a2c796-6e21-70f5-9e70-7471d21351c0', 'name', 'set', 'fact', '01a2c796-6e1d-772c-8b9f-e61655a423f7', 0, NULL, 'Bakkerij', 'Sent', '[]', 'accepted', 'user'),
  ('01a2c796-6e21-70f5-9e70-74731b76ff92', '01a2c796-6e21-70f5-9e70-7471d21351c0', 'shop', 'set', 'place_answer', NULL, 0, NULL, 'bakery', 'bakery', '["kind_guess"]', 'accepted', 'user'),
  ('01a2c796-7042-7473-a284-0534893590a5', '01a2c796-7042-7473-a284-05332f219b8a', 'name', 'set', 'fact', '01a2c796-703b-724f-9055-37f9ac724292', 0, NULL, 'Bakkerij', 'On its way', '[]', 'accepted', 'user'),
  ('01a2c796-7042-7473-a284-0535d4215958', '01a2c796-7042-7473-a284-05332f219b8a', 'shop', 'set', 'place_answer', NULL, 0, NULL, 'bakery', 'bakery', '["kind_guess"]', 'accepted', 'user'),
  ('01a2c796-704d-724b-a3d9-51f2b6b31d7f', '01a2c796-704d-724b-a3d9-51f17f80517d', 'name', 'set', 'fact', '01a2c796-704a-73a7-bf09-f8bafb012360', 0, NULL, 'Bakkerij', 'Final', '[]', 'accepted', 'user'),
  ('01a2c796-704d-724b-a3d9-51f3014e3170', '01a2c796-704d-724b-a3d9-51f17f80517d', 'shop', 'set', 'place_answer', NULL, 0, NULL, 'bakery', 'bakery', '["kind_guess"]', 'accepted', 'user');

INSERT INTO approvals (id, ticket_id, edit_id, payload_json, approved_at, withdrawn_at) VALUES
  ('01a2c796-6e22-7612-b594-9186b9c59919', '0193f0c2-0000-7000-8000-000000000101', '01a2c796-6e21-70f5-9e70-7471d21351c0', '{"format":1,"object":null,"version":null,"location":{"lat":52.5,"lon":52.5},"changes":[{"key":"name","old":null,"new":"Sent"},{"key":"shop","old":null,"new":"bakery"}]}', 6, NULL),
  ('01a2c796-7045-767e-b244-35a1382931fd', '0193f0c2-0000-7000-8000-000000000102', '01a2c796-7042-7473-a284-05332f219b8a', '{"format":1,"object":null,"version":null,"location":{"lat":52.5,"lon":52.5},"changes":[{"key":"name","old":null,"new":"On its way"},{"key":"shop","old":null,"new":"bakery"}]}', 6, NULL);

INSERT INTO jobs (id, ticket_id, kind, generation, input_json, status, attempts, run_after, error_code, error_detail, created_at, started_at, finished_at, phone, leased_until, starts) VALUES
  ('01a2c796-6e1b-73e3-a778-aa3d0f47e57b', '0193f0c2-0000-7000-8000-000000000101', 'read_photos', 1, '{}', 'succeeded', 0, 1, NULL, NULL, 1, 1798644854299, 2, '01a2c796-6e1b-73e3-a778-aa3e57803c41', 1798645034299, 1),
  ('01a2c796-6e1e-760f-a666-e014e60d307f', '0193f0c2-0000-7000-8000-000000000101', 'find_place', 1, '{}', 'succeeded', 0, 2, NULL, NULL, 2, 1798644854302, 3, '01a2c796-6e1e-760f-a666-e015b2d91db4', 1798645034302, 1),
  ('01a2c796-7031-7631-a2eb-b1b4254d1ba3', '0193f0c2-0000-7000-8000-000000000102', 'read_photos', 1, '{}', 'succeeded', 0, 1, NULL, NULL, 1, 1798644854835, 2, '01a2c796-7033-7262-8b9e-11ca53d4aed9', 1798645034835, 1),
  ('01a2c796-703c-718a-bdf5-57bccf08ccf3', '0193f0c2-0000-7000-8000-000000000102', 'find_place', 1, '{}', 'succeeded', 0, 2, NULL, NULL, 2, 1798644854844, 3, '01a2c796-703c-718a-bdf5-57bd645fa2e0', 1798645034844, 1),
  ('01a2c796-7047-724d-886f-ab56da222eb9', '0193f0c2-0000-7000-8000-000000000103', 'read_photos', 1, '{}', 'succeeded', 0, 1, NULL, NULL, 1, 1798644854855, 2, '01a2c796-7047-724d-886f-ab57a0119fef', 1798645034855, 1),
  ('01a2c796-704a-73a7-bf09-f8bccf4804f2', '0193f0c2-0000-7000-8000-000000000103', 'find_place', 1, '{}', 'succeeded', 0, 2, NULL, NULL, 2, 1798644854858, 3, '01a2c796-704a-73a7-bf09-f8bd671904ca', 1798645034858, 1),
  ('01a2c796-704f-77f0-a953-6f6d9cd49147', '0193f0c2-0000-7000-8000-000000000104', 'read_photos', 1, '{}', 'succeeded', 0, 1, NULL, NULL, 1, 1798644854863, 2, '01a2c796-704f-77f0-a953-6f6e21b88583', 1798645034863, 1),
  ('01a2c796-7050-73c1-b423-485fe5166aba', '0193f0c2-0000-7000-8000-000000000104', 'find_place', 1, '{}', 'succeeded', 0, 2, NULL, NULL, 2, 1798644854865, 3, '01a2c796-7051-7675-a4ff-8d53e671b8d1', 1798645034865, 1),
  ('01a2c796-7053-737e-9101-350f8b5b230c', '0193f0c2-0000-7000-8000-000000000105', 'read_photos', 1, '{}', 'succeeded', 0, 1, NULL, NULL, 1, 1798644854867, 2, '01a2c796-7053-737e-9101-3510dac63aa1', 1798645034867, 1),
  ('01a2c796-7056-702f-a2ef-126e7d41e038', '0193f0c2-0000-7000-8000-000000000105', 'find_place', 1, '{}', 'succeeded', 0, 2, NULL, NULL, 2, 1798644854870, 3, '01a2c796-7056-702f-a2ef-126fbef9f219', 1798645034870, 1),
  ('01a2c796-7058-75a2-a3da-cbbca529005a', '0193f0c2-0000-7000-8000-000000000106', 'read_photos', 1, '{}', 'queued', 0, 1, NULL, NULL, 1, NULL, NULL, NULL, NULL, 0);

INSERT INTO ticket_events (id, ticket_id, at, actor, kind, detail_json) VALUES
  (1, '0193f0c2-0000-7000-8000-000000000101', 1, 'user', 'add_photo', '{}'),
  (2, '0193f0c2-0000-7000-8000-000000000101', 2, 'worker', 'photos_read', '{}'),
  (3, '0193f0c2-0000-7000-8000-000000000101', 3, 'worker', 'place_searched', '{"settled":false}'),
  (4, '0193f0c2-0000-7000-8000-000000000101', 4, 'user', 'answer_place', '{"answer":"new"}'),
  (5, '0193f0c2-0000-7000-8000-000000000101', 6, 'user', 'done', '{}'),
  (6, '0193f0c2-0000-7000-8000-000000000101', 1798644854324, 'worker', 'sent', '{}'),
  (7, '0193f0c2-0000-7000-8000-000000000102', 1, 'user', 'add_photo', '{}'),
  (8, '0193f0c2-0000-7000-8000-000000000102', 2, 'worker', 'photos_read', '{}'),
  (9, '0193f0c2-0000-7000-8000-000000000102', 3, 'worker', 'place_searched', '{"settled":false}'),
  (10, '0193f0c2-0000-7000-8000-000000000102', 4, 'user', 'answer_place', '{"answer":"new"}'),
  (11, '0193f0c2-0000-7000-8000-000000000102', 6, 'user', 'done', '{}'),
  (12, '0193f0c2-0000-7000-8000-000000000103', 1, 'user', 'add_photo', '{}'),
  (13, '0193f0c2-0000-7000-8000-000000000103', 2, 'worker', 'photos_read', '{}'),
  (14, '0193f0c2-0000-7000-8000-000000000103', 3, 'worker', 'place_searched', '{"settled":false}'),
  (15, '0193f0c2-0000-7000-8000-000000000103', 4, 'user', 'answer_place', '{"answer":"new"}'),
  (16, '0193f0c2-0000-7000-8000-000000000104', 1, 'user', 'add_photo', '{}'),
  (17, '0193f0c2-0000-7000-8000-000000000104', 2, 'worker', 'photos_read', '{}'),
  (18, '0193f0c2-0000-7000-8000-000000000104', 3, 'worker', 'place_searched', '{"settled":false}'),
  (19, '0193f0c2-0000-7000-8000-000000000104', 7, 'user', 'skip', '{}'),
  (20, '0193f0c2-0000-7000-8000-000000000105', 1, 'user', 'add_photo', '{}'),
  (21, '0193f0c2-0000-7000-8000-000000000105', 2, 'worker', 'photos_read', '{}'),
  (22, '0193f0c2-0000-7000-8000-000000000105', 3, 'worker', 'place_searched', '{"settled":false}'),
  (23, '0193f0c2-0000-7000-8000-000000000106', 1, 'user', 'add_photo', '{}');

INSERT INTO osm_areas (id, walk_id, points_json, radius_m, data_as_of, places_json, fetched_at, houses_json) VALUES
  ('01a2c796-6e1a-7007-adc2-1e0db17632c8', '0193f0c2-0000-7000-8000-000000000001', '[[52.5,52.5]]', 340, NULL, '[{"object":"node/5","version":1,"lat":52.5,"lon":52.5,"tags":{"name":"Bakkerij","shop":"bakery"}},{"object":"node/1001","version":1,"lat":52.5,"lon":52.5,"tags":{"name":"Sent","shop":"bakery"}}]', 1798644854298, NULL);

INSERT INTO changesets (id, walk_id, osm_id, status, comment, error_detail, created_at, finished_at) VALUES
  ('01a2c796-6e32-714f-b19d-489382867b72', '0193f0c2-0000-7000-8000-000000000001', 1, 'done', 'Add Sent, as on its sign', NULL, 1798644854322, 1798644854324);

INSERT INTO sends (changeset_id, approval_id) VALUES
  ('01a2c796-6e32-714f-b19d-489382867b72', '01a2c796-6e22-7612-b594-9186b9c59919');

INSERT INTO results (approval_id, changeset_id, osm_type, osm_id, osm_version, sent_at) VALUES
  ('01a2c796-6e22-7612-b594-9186b9c59919', '01a2c796-6e32-714f-b19d-489382867b72', 'node', 1001, 1, 1798644854324);

INSERT INTO handled_commands (ticket_id, id, revision, handled_at) VALUES
  ('0193f0c2-0000-7000-8000-000000000103', '0193f0c2-0000-7000-8000-000000000201', 6, 5);

INSERT INTO approval_ends (approval_id, why, object_json, ended_at) VALUES
  ('01a2c796-6e22-7612-b594-9186b9c59919', NULL, '{"object":"node/1001","version":1,"lat":52.5,"lon":52.5,"tags":{"name":"Sent","shop":"bakery"}}', 1798644854324);
