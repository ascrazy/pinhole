-- The app only asks which place a photo shows, and no longer what happened to it. Another name is a
-- change like any other. The columns still accept the old answers, but nothing writes them.
UPDATE tickets SET place_answer = 'same' WHERE place_answer IN ('renamed', 'taken_over', 'gone');
UPDATE searches SET suggested_answer = 'same'
WHERE suggested_answer IN ('renamed', 'taken_over', 'gone');
